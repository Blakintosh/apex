//! Splices edits into a GDT's bytes (C# `GdtSplicer`). Only the bytes of changed assets change: a changed value is
//! replaced between its quotes, a removed key loses its line, a new key gets a line in APE's order (see
//! `insert_keys`), a renamed asset gets its new name between the header quotes, a deleted asset loses its block, and
//! new assets are added before the file's outer `}`. Every other byte stays as it was, and the result is checked
//! before it is returned (`verify`): a GDT the user saves must read the same everywhere except the values they changed,
//! or APE and the BO3 tools may misread it.
//!
//! The same call detects conflicts. An edit records the values Apex read; a key whose value on disk is neither that
//! nor the new value was changed by someone else. Splicing a save's edits over the bytes on disk now (the save does
//! this when the file's stamp changed) lists which assets overlap.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use crate::edits::{
    AssetConflict, AssetConflictKind, AssetEdit, KeyConflict, KeyOrder, ValueMap, eq_ignore_case, fold_key, same_values,
};
use crate::encoding::GdtEncoding;
use crate::layout::{self, AssetSpan, Layout, PropSpan};
use crate::lex::{QUOTE, SLASH};

/// The bytes of a new, empty GDT, as APE writes one.
pub const EMPTY_FILE: &[u8] = b"{\r\n}\r\n";

/// True when `file` holds nothing but its outer braces and whitespace: removing it loses nothing.
pub fn is_empty_shell(file: &[u8]) -> bool {
    let mut seen = 0;
    for &b in file {
        if b <= b' ' {
            continue;
        }
        let want = if seen == 0 { b'{' } else { b'}' };
        seen += 1;
        if b != want || seen > 2 {
            return false;
        }
    }
    seen == 2
}

/// The outcome of splicing a set of edits into a GDT's bytes.
#[derive(Clone, Debug, Default)]
pub struct SpliceResult {
    /// The new file, or `None` when there were conflicts or problems.
    pub bytes: Option<Vec<u8>>,
    /// The new file differs from the original.
    pub changed: bool,
    pub conflicts: Vec<AssetConflict>,
    /// Edits that can't be written at all (a value a GDT can't hold, a body Apex can't edit safely).
    pub problems: Vec<SpliceProblem>,
    /// The new file's layout (set with `bytes`).
    pub layout: Option<Layout>,
    /// Every asset of the new file that was in the original, keyed by its body offset in the original.
    pub survivors: HashMap<usize, AssetSpan>,
    /// Where each written (changed or new) asset landed in the new file, keyed by its edit's index.
    pub placed: HashMap<usize, AssetSpan>,
}

/// Which text of an edit can't be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextRole {
    Name { asset: String },
    Parent { asset: String },
    Type { asset: String },
    Key { asset: String },
    Value { asset: String, key: String },
}

impl fmt::Display for TextRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextRole::Name { asset } => write!(f, "The name of “{asset}”"),
            TextRole::Parent { asset } => write!(f, "{asset}'s parent"),
            TextRole::Type { asset } => write!(f, "{asset}'s type"),
            TextRole::Key { asset } => write!(f, "A key of {asset}"),
            TextRole::Value { asset, key } => write!(f, "{asset} · {key}"),
        }
    }
}

/// Why a piece of text can't go in a GDT. A GDT string runs from one double quote to the next with no escapes, so it
/// can't hold a double quote or a line break (APE's own files never have one). U+FFFD means Apex couldn't read the
/// original bytes, so writing it back would change them. A character the file's code page has no byte for would reach
/// APE as something else. All of these are refused rather than silently altered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TextFault {
    #[error("is empty.")]
    Empty,
    #[error("contains a double quote, which a GDT can't hold.")]
    Quote,
    #[error("contains a line break, which a GDT can't hold.")]
    LineBreak,
    #[error("contains a null character.")]
    Nul,
    #[error("contains characters Apex couldn't read from the file, so it can't write them back exactly.")]
    Unreadable,
    #[error("contains “{ch}”, which a GDT can't hold ({code_page}, as APE writes them).")]
    OutsideCodePage { ch: String, code_page: String },
}

/// An edit that can't be written, in the words the save shows.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpliceProblem {
    #[error("{what} {fault}")]
    Unwritable { what: TextRole, fault: TextFault },
    #[error("{0} is part of this save twice.")]
    EditedTwice(String),
    #[error("{0}: Apex doesn't know its type, so it can't write it as a root asset.")]
    UnknownRootType(String),
    #[error("{0}: its header isn't in a form Apex can edit safely. Edit it in a text editor or APE.")]
    IrregularHeader(String),
    #[error("{0}: its parent isn't quoted in the GDT, so Apex can't change it.")]
    ParentNotQuoted(String),
    #[error("{0}: its type isn't quoted in the GDT, so Apex can't change it.")]
    TypeNotQuoted(String),
    #[error("{0}: its text in the GDT isn't in a form Apex can edit safely. Edit it in a text editor or APE.")]
    IrregularBody(String),
    #[error(
        "{asset}'s {extension} values in the .gdtx hold text that isn't a \"key\" \"value\" pair or a // comment, so Apex can't change them safely. Edit that block in a text editor."
    )]
    IrregularBlock { asset: String, extension: String },
    #[error(
        "{asset}: Apex can't remove {key} without the comment between it and its value. Move the comment off that line in a text editor."
    )]
    CommentInsidePair { asset: String, key: String },
    #[error("Apex can't add assets to this GDT: its closing brace doesn't sit on a line of its own.")]
    CloseBraceNotOnOwnLine,
}

/// A splice produced a file that failed its own check. Always a bug in Apex; nothing may be written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpliceVerificationError {
    #[error("Two changes overlap in the file.")]
    Overlap,
    #[error("The new file has {found} assets where {expected} were expected.")]
    AssetCount { found: usize, expected: usize },
    #[error("{0} changed although it wasn't edited.")]
    UntouchedChanged(String),
    #[error("{0}'s header didn't come out as expected.")]
    Header(String),
    #[error("{0} doesn't read back with its changes.")]
    ReadBack(String),
    #[error("New asset {0}'s header didn't come out as expected.")]
    NewHeader(String),
    #[error("New asset {0} doesn't read back with its values.")]
    NewReadBack(String),
    #[error("Text between assets changed.")]
    FrameChanged,
}

/// Whether `text` can go in a GDT as `what` (C# `GdtSplicer.Problem`).
pub fn text_fault(text: &str, allow_empty: bool, enc: GdtEncoding) -> Option<TextFault> {
    if !allow_empty && text.is_empty() {
        return Some(TextFault::Empty);
    }
    for c in text.chars() {
        match c {
            '"' => return Some(TextFault::Quote),
            '\r' | '\n' => return Some(TextFault::LineBreak),
            '\0' => return Some(TextFault::Nul),
            '\u{FFFD}' => return Some(TextFault::Unreadable),
            _ => {}
        }
    }
    enc.can_hold(text).err().map(|ch| TextFault::OutsideCodePage { ch, code_page: enc.name().to_ascii_lowercase() })
}

// ── The splice ──────────────────────────────────────────────────────────────

/// A change to the original bytes: `start..end` replaced by `text`.
struct Patch {
    start: usize,
    end: usize,
    text: Vec<u8>,
}

impl Patch {
    fn new(start: usize, end: usize, text: Vec<u8>) -> Patch {
        Patch { start, end, text }
    }
}

/// What every step of one splice shares.
struct Splicer<'a> {
    file: &'a [u8],
    layout: &'a Layout,
    enc: GdtEncoding,
    order: KeyOrder,
    sidecar: bool,
    patches: Vec<Patch>,
    problems: Vec<SpliceProblem>,
    conflicts: Vec<AssetConflict>,
}

/// Splices `edits` into `original`. `sidecar` means the file is a `.gdtx`: an asset name appears once per extension
/// id, so a block is known by both, a new block's header holds its extension id as is (a GDT's holds its type's
/// `.gdf`), and keys are kept in the numeric-aware order. Conflicts and problems come back in the result with no
/// bytes; `Err` means the spliced file failed its own check, which is a bug: write nothing.
pub fn splice(
    original: &[u8],
    edits: &[AssetEdit],
    sidecar: bool,
    enc: GdtEncoding,
) -> Result<SpliceResult, SpliceVerificationError> {
    let layout = Layout::scan(original, enc);
    let assets = &layout.assets;
    let mut s = Splicer {
        file: original,
        layout: &layout,
        enc,
        order: if sidecar { KeyOrder::Extension } else { KeyOrder::Ape },
        sidecar,
        patches: Vec::new(),
        problems: Vec::new(),
        conflicts: Vec::new(),
    };

    for e in edits {
        validate(e, enc, &mut s.problems);
    }

    let target = s.find_targets(edits);
    s.check_names(edits, &target);

    for (&index, &ei) in &target {
        let a = &assets[index];
        let e = &edits[ei];
        if e.delete {
            if let Some(seen) = &e.baseline {
                let now = layout::read_values(a.body(original), enc);
                if !same_values(&now, seen) {
                    s.conflicts.push(AssetConflict::new(
                        ei,
                        e,
                        AssetConflictKind::ChangedBeforeDelete,
                        differences(seen, &now),
                    ));
                }
            }
            s.patches.push(Patch::new(a.block_start, a.block_end, Vec::new()));
            continue;
        }
        s.splice_header(a, e);
        s.splice_body(a, ei, e);
    }

    let added: Vec<usize> = (0..edits.len()).filter(|&i| edits[i].is_new()).collect();
    if !added.is_empty() {
        match layout.outer_close.and_then(|close| layout::line_start_if_clean(original, close).0) {
            None => s.problems.push(SpliceProblem::CloseBraceNotOnOwnLine),
            Some(at) => {
                let mut text = String::new();
                for &ei in &added {
                    render_asset(&mut text, &edits[ei], &layout, sidecar, s.order);
                }
                let bytes = s.bytes(&text);
                s.patches.push(Patch::new(at, at, bytes));
            }
        }
    }

    if !s.problems.is_empty() || !s.conflicts.is_empty() {
        return Ok(SpliceResult { problems: s.problems, conflicts: s.conflicts, ..SpliceResult::default() });
    }

    let bytes = apply(original, s.patches)?;
    let new_layout = Layout::scan(&bytes, enc);
    let mut result = SpliceResult {
        changed: bytes != original,
        layout: Some(new_layout),
        bytes: Some(bytes),
        ..SpliceResult::default()
    };
    verify(original, &layout, &mut result, &target, edits, &added, enc)?;
    Ok(result)
}

impl Splicer<'_> {
    /// A block's identity: its name, and in a .gdtx its extension id too. Compared ignoring case.
    fn id(&self, name: &str, kind: &str) -> String {
        let id = if self.sidecar { format!("{name}\0{kind}") } else { name.to_string() };
        fold_key(&id).into_owned()
    }

    fn id_of(&self, a: &AssetSpan) -> String {
        self.id(&a.name, if a.is_derived { "" } else { &a.type_or_parent })
    }

    /// Which asset of this file each existing edit is about, as asset index to edit index: the asset at the edit's
    /// offset if it still has its name there, else the only one by that name. Neither is a conflict (missing, or
    /// ambiguous when several share the name); one asset edited twice is a problem.
    fn find_targets(&mut self, edits: &[AssetEdit]) -> BTreeMap<usize, usize> {
        let assets = &self.layout.assets;
        let by_offset: HashMap<usize, usize> = assets.iter().enumerate().map(|(i, a)| (a.body_start, i)).collect();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, a) in assets.iter().enumerate() {
            by_name.entry(self.id_of(a)).or_default().push(i);
        }
        let mut target = BTreeMap::new();
        for (ei, e) in edits.iter().enumerate() {
            let Some(disk) = &e.disk else { continue };
            let want = self.id(&disk.name, &e.gdf_type);
            let index = match by_offset.get(&disk.body_offset) {
                Some(&at) if self.id_of(&assets[at]) == want => at,
                _ => match by_name.get(&want) {
                    Some(named) if named.len() == 1 => named[0],
                    found => {
                        let kind = if found.is_some() {
                            AssetConflictKind::Ambiguous
                        } else {
                            AssetConflictKind::MissingOnDisk
                        };
                        self.conflicts.push(AssetConflict::new(ei, e, kind, Vec::new()));
                        continue;
                    }
                },
            };
            match target.entry(index) {
                Entry::Occupied(_) => self.problems.push(SpliceProblem::EditedTwice(disk.name.clone())),
                Entry::Vacant(slot) => {
                    slot.insert(ei);
                }
            }
        }
        target
    }

    /// Names after the save: a new or renamed asset may not take a name another asset in the file keeps.
    fn check_names(&mut self, edits: &[AssetEdit], target: &BTreeMap<usize, usize>) {
        let mut final_names: HashMap<String, usize> = HashMap::new();
        for (i, a) in self.layout.assets.iter().enumerate() {
            let name = match target.get(&i) {
                Some(&ei) if edits[ei].delete => continue,
                Some(&ei) => self.id(&edits[ei].name, &edits[ei].gdf_type),
                None => self.id_of(a),
            };
            *final_names.entry(name).or_default() += 1;
        }
        for e in edits.iter().filter(|e| e.is_new()) {
            *final_names.entry(self.id(&e.name, &e.gdf_type)).or_default() += 1;
        }
        for (ei, e) in edits.iter().enumerate() {
            if e.delete {
                continue;
            }
            let renamed = e.is_new() || e.disk.as_ref().is_some_and(|d| !eq_ignore_case(&d.name, &e.name));
            if renamed && final_names.get(&self.id(&e.name, &e.gdf_type)).copied().unwrap_or(0) > 1 {
                self.conflicts.push(AssetConflict::new(ei, e, AssetConflictKind::NameTaken, Vec::new()));
            }
        }
    }

    /// Text in the file's code page. Text it can't hold was already reported by `validate`, which fails the whole
    /// splice, so such a patch is never written.
    fn bytes(&self, text: &str) -> Vec<u8> {
        self.enc.encode(text).map(|b| b.into_owned()).unwrap_or_default()
    }

    // ── Header ──────────────────────────────────────────────────────────────

    fn splice_header(&mut self, a: &AssetSpan, e: &AssetEdit) {
        let file = self.file;
        if e.name != a.name {
            let name = self.bytes(&e.name);
            self.patches.push(Patch::new(a.name_start, a.name_end, name));
        }
        if e.parent.is_some() != a.is_derived {
            // Underive (or its undo): the header's ( "type.gdf" ) and [ "parent" ] swap, written as APE writes them.
            if e.parent.is_none() && e.gdf_type.is_empty() {
                self.problems.push(SpliceProblem::UnknownRootType(a.name.clone()));
                return;
            }
            let open = skip_blanks(file, a.name_end + 1, a.body_start);
            let close = if a.is_derived { b']' } else { b')' };
            let mut end = a.type_range.map_or(open + 1, |(_, te)| te + 1);
            while end < a.body_start && file[end] != close {
                end += 1;
            }
            let opener = if a.is_derived { b'[' } else { b'(' };
            if open >= a.body_start || file[open] != opener || end >= a.body_start {
                self.problems.push(SpliceProblem::IrregularHeader(a.name.clone()));
                return;
            }
            let header = match &e.parent {
                Some(p) => format!("[ \"{p}\" ]"),
                None => format!("( \"{}.gdf\" )", e.gdf_type),
            };
            let header = self.bytes(&header);
            self.patches.push(Patch::new(open, end + 1, header));
            return;
        }
        if a.is_derived {
            let Some(parent) = &e.parent else { return };
            if *parent != a.type_or_parent {
                match a.type_range {
                    None => self.problems.push(SpliceProblem::ParentNotQuoted(a.name.clone())),
                    Some((ts, te)) => {
                        let text = self.bytes(parent);
                        self.patches.push(Patch::new(ts, te, text));
                    }
                }
            }
        } else if !e.gdf_type.is_empty() && !eq_ignore_case(&e.gdf_type, &a.type_or_parent) {
            // Change weapon class: the root's ( "type.gdf" ) names the new deffile, spelled as the file spells it.
            let Some((ts, te)) = a.type_range else {
                self.problems.push(SpliceProblem::TypeNotQuoted(a.name.clone()));
                return;
            };
            let gdf = te - ts >= 4 && file[te - 4..te].eq_ignore_ascii_case(b".gdf");
            let text = if gdf { format!("{}.gdf", e.gdf_type) } else { e.gdf_type.clone() };
            let text = self.bytes(&text);
            self.patches.push(Patch::new(ts, te, text));
        }
    }

    // ── Body ────────────────────────────────────────────────────────────────

    fn splice_body(&mut self, a: &AssetSpan, ei: usize, e: &AssetEdit) {
        let Some(set) = e.set.as_ref().filter(|s| !s.is_empty()) else { return };
        let file = self.file;
        let (props, regular) = layout::scan_props(file, a, self.enc);
        if !regular || !a.closed {
            // Reading stops at such text, so a write can't know what follows it: refused rather than guessed at.
            self.problems.push(if self.sidecar {
                SpliceProblem::IrregularBlock { asset: a.name.clone(), extension: a.type_or_parent.clone() }
            } else {
                SpliceProblem::IrregularBody(a.name.clone())
            });
            return;
        }

        // What the loader reads for each key: the last occurrence wins.
        let current: ValueMap<String> = props.iter().map(|p| (p.key.clone(), p.value.clone())).collect();

        if let Some(baseline) = &e.baseline {
            let mut keys = Vec::new();
            for (key, value) in set.iter() {
                let on_disk = current.get(key);
                let was = baseline.get(key);
                if on_disk != was && on_disk != value.as_ref() {
                    keys.push(KeyConflict {
                        key: key.to_string(),
                        was: was.cloned(),
                        on_disk: on_disk.cloned(),
                        mine: value.clone(),
                    });
                }
            }
            if !keys.is_empty() {
                self.conflicts.push(AssetConflict::new(ei, e, AssetConflictKind::ValuesChanged, keys));
            }
        }

        if self.order == KeyOrder::Extension && needs_sorting(file, &props, set, self.order) {
            self.sort_body(&props, &current, set);
            return;
        }

        let mut removed = HashSet::new();
        let mut inserts = Vec::new();
        for (key, value) in set.iter() {
            let mut any = false;
            for (i, p) in props.iter().enumerate() {
                if !eq_ignore_case(&p.key, key) {
                    continue;
                }
                any = true;
                match value {
                    None => {
                        if comment_inside(file, p) {
                            self.problems
                                .push(SpliceProblem::CommentInsidePair { asset: a.name.clone(), key: p.key.clone() });
                            continue;
                        }
                        removed.insert(i);
                        let patch = if p.line_has_only_this {
                            Patch::new(p.line_start, p.line_end, Vec::new())
                        } else {
                            Patch::new(p.key_quote, skip_blanks(file, p.value_end + 1, a.body_end), Vec::new())
                        };
                        self.patches.push(patch);
                    }
                    Some(v) if *v != p.value => {
                        let text = self.bytes(v);
                        self.patches.push(Patch::new(p.value_start, p.value_end, text));
                    }
                    Some(_) => {}
                }
            }
            if let (false, Some(v)) = (any, value) {
                inserts.push((key.to_string(), v.clone()));
            }
        }
        if !inserts.is_empty() {
            self.insert_keys(a, &props, &removed, inserts);
        }
    }

    /// The block's lines, edited, in key order, in the place and indentation of the lines they replace.
    fn sort_body(&mut self, props: &[PropSpan], current: &ValueMap<String>, set: &ValueMap<Option<String>>) {
        let mut values = current.clone();
        for (key, value) in set.iter() {
            match value {
                None => {
                    values.remove(key);
                }
                Some(v) => values.insert(key, v.clone()),
            }
        }
        let (Some(first), Some(last)) = (props.first(), props.last()) else { return };
        // Each key keeps its file spelling; a new one is spelled as the edit has it.
        let mut spelling: ValueMap<String> = ValueMap::new();
        for p in props {
            if !spelling.contains_key(&p.key) {
                spelling.insert(p.key.clone(), p.key.clone());
            }
        }
        let eol = if first.eol.is_empty() { self.layout.eol } else { first.eol };
        let mut keys: Vec<(String, &str)> = values
            .iter()
            .map(|(k, v)| (spelling.get(k).cloned().unwrap_or_else(|| k.to_string()), v.as_str()))
            .collect();
        keys.sort_by(|x, y| self.order.compare(&x.0, &y.0));
        let mut text = String::new();
        for (k, v) in keys {
            text.push_str(&first.indent);
            text.push_str(&line(&k, v));
            text.push_str(eol);
        }
        let text = self.bytes(&text);
        self.patches.push(Patch::new(first.line_start, last.line_end, text));
    }

    /// New keys go where APE would put them. APE writes an asset's keys sorted case-insensitively (every APE-written
    /// asset in the corpus is), so in a sorted body a new key goes in its sorted place. A body that isn't sorted wasn't
    /// written by APE; there the new keys go after the last one, rather than reordering anything. A `.gdtx` is sorted
    /// by the numeric-aware order instead. A new line copies the indentation and line ending of the line it goes
    /// before (or after), so a file with mixed line endings can get a line ending its neighbours have.
    fn insert_keys(
        &mut self,
        a: &AssetSpan,
        props: &[PropSpan],
        removed: &HashSet<usize>,
        mut inserts: Vec<(String, String)>,
    ) {
        let file = self.file;
        let layout = self.layout;
        let order = self.order;
        inserts.sort_by(|x, y| order.compare(&x.0, &y.0));
        let kept: Vec<&PropSpan> =
            props.iter().enumerate().filter(|(i, _)| !removed.contains(i)).map(|(_, p)| p).collect();

        let Some(&last) = kept.last() else {
            // Empty body: the lines go right after the opening brace's line.
            let eol = layout.eol;
            let mut text = String::new();
            let at = layout::end_of_line_after(file, a.body_start);
            if at == a.body_start {
                text.push_str(eol);
            }
            for (k, v) in &inserts {
                text.push_str(&layout.prop_indent);
                text.push_str(&line(k, v));
                text.push_str(eol);
            }
            if at == a.body_start {
                text.push_str(&layout.close_indent);
            }
            let text = self.bytes(&text);
            self.patches.push(Patch::new(at, at, text));
            return;
        };

        let sorted = kept.windows(2).all(|w| order.compare(&w[0].key, &w[1].key).is_le());
        for (k, v) in &inserts {
            let before = if sorted { kept.iter().find(|p| order.compare(&p.key, k).is_gt()) } else { None };
            let (at, text) = match before {
                Some(b) if b.line_has_only_this => (b.line_start, format!("{}{}{}", b.indent, line(k, v), b.eol)),
                Some(b) => (b.key_quote, format!("{} ", line(k, v))),
                None if !last.eol.is_empty() => {
                    let indent = if last.line_has_only_this { &last.indent } else { &layout.prop_indent };
                    (last.line_end, format!("{indent}{}{}", line(k, v), last.eol))
                }
                None => (last.value_end + 1, format!("{}{}{}", layout.eol, layout.prop_indent, line(k, v))),
            };
            let text = self.bytes(&text);
            self.patches.push(Patch::new(at, at, text));
        }
    }
}

/// A `.gdtx` block whose numbered keys an edit touches but whose lines aren't in key order (written by hand, or by an
/// older Apex): splicing would leave wtKick10 before wtKick2, and weapon-tech reads numbered keys in file order. Only a
/// block whose every key has a line of its own, each key once, the lines one after another, and whose other tables
/// and keys are already in order, is rewritten; anything odder is spliced as it is (a rewrite keeps one line per key,
/// so a key written twice would silently lose a line, a comment or blank line between keys would go, and a table the
/// edit didn't touch would move).
fn needs_sorting(file: &[u8], props: &[PropSpan], set: &ValueMap<Option<String>>, order: KeyOrder) -> bool {
    if props.len() < 2
        || !set.keys().any(|k| k.as_bytes().last().is_some_and(u8::is_ascii_digit))
        || props.iter().any(|p| !p.line_has_only_this)
    {
        return false;
    }
    let distinct: HashSet<String> = props.iter().map(|p| fold_key(&p.key).into_owned()).collect();
    if distinct.len() != props.len() {
        return false;
    }
    if props.windows(2).any(|w| w[1].line_start != w[0].line_end) {
        return false;
    }
    if props.iter().any(|p| comment_inside(file, p)) {
        return false;
    }
    // Lines of tables the edit doesn't touch never move against each other: a table nobody edited stays as written.
    let touched: HashSet<String> = set.keys().filter_map(stem).map(|s| fold_key(s).into_owned()).collect();
    let others: Vec<&PropSpan> =
        props.iter().filter(|p| stem(&p.key).is_none_or(|s| !touched.contains(fold_key(s).as_ref()))).collect();
    if others.windows(2).any(|w| order.compare(&w[0].key, &w[1].key).is_gt()) {
        return false;
    }
    props.windows(2).any(|w| order.compare(&w[0].key, &w[1].key).is_gt())
}

/// A numbered key's stem (wtKick for wtKick12, wtKick01), or `None` for a key not ending in digits (or all digits).
fn stem(key: &str) -> Option<&str> {
    let end = key.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (end < key.len() && end > 0).then(|| &key[..end])
}

/// A `//` comment sits between the key and its value, so the pair's bytes hold text that isn't the pair's.
fn comment_inside(file: &[u8], p: &PropSpan) -> bool {
    // Between the key's closing quote and the value's opening one there is only whitespace and comments.
    let pair = &file[p.key_quote + 1..p.value_start - 1];
    pair.iter().position(|&b| b == QUOTE).is_some_and(|close| pair[close + 1..].contains(&SLASH))
}

fn line(key: &str, value: &str) -> String {
    format!("\"{key}\" \"{value}\"")
}

fn skip_blanks(s: &[u8], mut from: usize, limit: usize) -> usize {
    while from < limit && matches!(s[from], b' ' | b'\t') {
        from += 1;
    }
    from
}

// ── New assets ──────────────────────────────────────────────────────────────

/// A new asset in the file's own indentation and line ending, keys in the file's order.
fn render_asset(out: &mut String, e: &AssetEdit, layout: &Layout, sidecar: bool, order: KeyOrder) {
    let eol = layout.eol;
    out.push_str(&layout.asset_indent);
    out.push_str(&format!("\"{}\"", e.name));
    match &e.parent {
        Some(p) => out.push_str(&format!(" [ \"{p}\" ]")),
        None if sidecar => out.push_str(&format!(" ( \"{}\" )", e.gdf_type)),
        None => out.push_str(&format!(" ( \"{}.gdf\" )", e.gdf_type)),
    }
    out.push_str(eol);
    out.push_str(&layout.brace_indent);
    out.push('{');
    out.push_str(eol);
    if let Some(full) = &e.full {
        let mut keys: Vec<(&str, &String)> = full.iter().collect();
        keys.sort_by(|x, y| order.compare(x.0, y.0));
        for (k, v) in keys {
            out.push_str(&layout.prop_indent);
            out.push_str(&line(k, v));
            out.push_str(eol);
        }
    }
    out.push_str(&layout.close_indent);
    out.push('}');
    out.push_str(eol);
}

// ── Values a GDT can hold ───────────────────────────────────────────────────

fn validate(e: &AssetEdit, enc: GdtEncoding, problems: &mut Vec<SpliceProblem>) {
    let mut check = |what: TextRole, text: &str, allow_empty: bool| {
        if let Some(fault) = text_fault(text, allow_empty, enc) {
            problems.push(SpliceProblem::Unwritable { what, fault });
        }
    };
    if e.delete {
        return;
    }
    let asset = || e.name.clone();
    check(TextRole::Name { asset: asset() }, &e.name, false);
    if let Some(parent) = &e.parent {
        check(TextRole::Parent { asset: asset() }, parent, false);
    } else if e.is_new() {
        check(TextRole::Type { asset: asset() }, &e.gdf_type, false);
    }
    // An existing asset's changes, else a new asset's values (C# checks `Set ?? Full`).
    let values: Vec<(&str, Option<&str>)> = match (&e.set, &e.full) {
        (Some(set), _) => set.iter().map(|(k, v)| (k, v.as_deref())).collect(),
        (None, Some(full)) => full.iter().map(|(k, v)| (k, Some(v.as_str()))).collect(),
        (None, None) => Vec::new(),
    };
    for (key, value) in values {
        check(TextRole::Key { asset: asset() }, key, false);
        if let Some(v) = value {
            check(TextRole::Value { asset: asset(), key: key.to_string() }, v, true);
        }
    }
}

// ── Applying and checking ───────────────────────────────────────────────────

fn apply(original: &[u8], patches: Vec<Patch>) -> Result<Vec<u8>, SpliceVerificationError> {
    // Insertions sort before a removal starting at the same byte; otherwise patches keep the order they were made in
    // (the sort is stable).
    let mut ordered = patches;
    ordered.sort_by_key(|p| (p.start, p.end > p.start));
    let mut out = Vec::with_capacity(original.len());
    let mut src = 0;
    for p in &ordered {
        if p.start < src {
            return Err(SpliceVerificationError::Overlap);
        }
        out.extend_from_slice(&original[src..p.start]);
        out.extend_from_slice(&p.text);
        src = p.end;
    }
    out.extend_from_slice(&original[src..]);
    Ok(out)
}

/// Proves the new file says what was asked and nothing else: the same assets in the same order (deleted ones gone,
/// new ones at the end), every untouched asset byte-identical, every written asset reading back as the original with
/// exactly its changes applied (or, if new, as its values), and every byte between assets unchanged.
fn verify(
    original: &[u8],
    before: &Layout,
    result: &mut SpliceResult,
    target: &BTreeMap<usize, usize>,
    edits: &[AssetEdit],
    added: &[usize],
    enc: GdtEncoding,
) -> Result<(), SpliceVerificationError> {
    use SpliceVerificationError as V;
    let (Some(bytes), Some(after)) = (&result.bytes, &result.layout) else { return Ok(()) };

    // (index in the original or None for a new asset, index of its edit)
    let mut expected: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    for i in 0..before.assets.len() {
        let e = target.get(&i).copied();
        if e.is_some_and(|ei| edits[ei].delete) {
            continue;
        }
        expected.push((Some(i), e));
    }
    expected.extend(added.iter().map(|&ei| (None, Some(ei))));
    if expected.len() != after.assets.len() {
        return Err(V::AssetCount { found: after.assets.len(), expected: expected.len() });
    }

    let expect = |ok: bool, err: V| if ok { Ok(()) } else { Err(err) };
    for (j, &(old, ei)) in expected.iter().enumerate() {
        let now = &after.assets[j];
        match (old, ei) {
            (Some(old), None) => {
                let was = &before.assets[old];
                result.survivors.insert(was.body_start, now.clone());
                expect(was.block(original) == now.block(bytes), V::UntouchedChanged(was.name.clone()))?;
            }
            (Some(old), Some(ei)) => {
                let was = &before.assets[old];
                let e = &edits[ei];
                result.survivors.insert(was.body_start, now.clone());
                let derived = e.parent.is_some();
                let header = if derived {
                    e.parent.as_deref() == Some(now.type_or_parent.as_str())
                } else if was.is_derived || !e.gdf_type.is_empty() {
                    let want = if e.gdf_type.is_empty() { &was.type_or_parent } else { &e.gdf_type };
                    eq_ignore_case(&now.type_or_parent, want)
                } else {
                    now.type_or_parent == was.type_or_parent
                };
                expect(
                    now.name == e.name && now.is_derived == derived && header && now.closed,
                    V::Header(e.name.clone()),
                )?;
                let mut want = layout::read_values(was.body(original), enc);
                if let Some(set) = &e.set {
                    for (k, v) in set.iter() {
                        match v {
                            None => {
                                want.remove(k);
                            }
                            Some(v) => want.insert(k, v.clone()),
                        }
                    }
                }
                expect(same_values(&layout::read_values(now.body(bytes), enc), &want), V::ReadBack(e.name.clone()))?;
                result.placed.insert(ei, now.clone());
            }
            (None, Some(ei)) => {
                let e = &edits[ei];
                let header = match &e.parent {
                    Some(p) => now.type_or_parent == *p,
                    None => eq_ignore_case(&now.type_or_parent, &e.gdf_type),
                };
                expect(
                    now.name == e.name && now.is_derived == e.parent.is_some() && now.closed && header,
                    V::NewHeader(e.name.clone()),
                )?;
                let want = e.full.clone().unwrap_or_default();
                expect(same_values(&layout::read_values(now.body(bytes), enc), &want), V::NewReadBack(e.name.clone()))?;
                result.placed.insert(ei, now.clone());
            }
            (None, None) => {}
        }
    }

    expect(frame(original, before) == frame(bytes, after), V::FrameChanged)
}

/// The file with every asset block cut out: what must never change.
fn frame(file: &[u8], layout: &Layout) -> Vec<u8> {
    let mut frame = Vec::with_capacity(file.len());
    let mut at = 0;
    for a in &layout.assets {
        frame.extend_from_slice(&file[at..a.block_start]);
        at = a.block_end;
    }
    frame.extend_from_slice(&file[at..]);
    frame
}

/// The keys whose value differs between what Apex read and what the file has now (for a deleted asset's conflict).
fn differences(was: &ValueMap<String>, now: &ValueMap<String>) -> Vec<KeyConflict> {
    let mut list = Vec::new();
    for (k, v) in was.iter() {
        let n = now.get(k);
        if n != Some(v) {
            list.push(KeyConflict { key: k.to_string(), was: Some(v.clone()), on_disk: n.cloned(), mine: None });
        }
    }
    for (k, n) in now.iter() {
        if !was.contains_key(k) {
            list.push(KeyConflict { key: k.to_string(), was: None, on_disk: Some(n.clone()), mine: None });
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_shell() {
        assert!(is_empty_shell(EMPTY_FILE));
        assert!(is_empty_shell(b" {\n\n} "));
        assert!(!is_empty_shell(b"{"));
        assert!(!is_empty_shell(b"{}}"));
        assert!(!is_empty_shell(b"{ \"a\" }"));
        assert!(!is_empty_shell(b"}{"));
        assert!(!is_empty_shell(b""));
    }

    #[test]
    fn text_faults_in_order() {
        let enc = GdtEncoding::western();
        assert_eq!(text_fault("", false, enc), Some(TextFault::Empty));
        assert_eq!(text_fault("", true, enc), None);
        assert_eq!(text_fault("a\"b\n", true, enc), Some(TextFault::Quote));
        assert_eq!(text_fault("a\rb", true, enc), Some(TextFault::LineBreak));
        assert_eq!(text_fault("a\0", true, enc), Some(TextFault::Nul));
        assert_eq!(text_fault("a\u{FFFD}", true, enc), Some(TextFault::Unreadable));
        assert_eq!(text_fault("Benét", true, enc), None);
        assert_eq!(
            text_fault("Benét 中文", true, enc),
            Some(TextFault::OutsideCodePage { ch: "中".into(), code_page: "windows-1252".into() })
        );
    }

    #[test]
    fn messages_match_the_csharp_text() {
        let p = SpliceProblem::Unwritable {
            what: TextRole::Value { asset: "other".into(), key: "type".into() },
            fault: TextFault::Quote,
        };
        assert_eq!(p.to_string(), "other · type contains a double quote, which a GDT can't hold.");
        let p = SpliceProblem::Unwritable {
            what: TextRole::Name { asset: "x".into() },
            fault: TextFault::OutsideCodePage { ch: "中".into(), code_page: "windows-1252".into() },
        };
        assert_eq!(
            p.to_string(),
            "The name of “x” contains “中”, which a GDT can't hold (windows-1252, as APE writes them)."
        );
        assert_eq!(
            SpliceVerificationError::AssetCount { found: 2, expected: 3 }.to_string(),
            "The new file has 2 assets where 3 were expected."
        );
    }

    #[test]
    fn apply_puts_insertions_before_a_removal_at_the_same_byte_and_refuses_overlaps() {
        let out = apply(
            b"abcdef",
            vec![Patch::new(2, 4, vec![]), Patch::new(2, 2, b"X".to_vec()), Patch::new(2, 2, b"Y".to_vec())],
        );
        assert_eq!(out.unwrap(), b"abXYef");
        assert_eq!(
            apply(b"abcdef", vec![Patch::new(1, 4, vec![]), Patch::new(3, 5, vec![])]),
            Err(SpliceVerificationError::Overlap)
        );
    }

    #[test]
    fn stems() {
        assert_eq!(stem("wtKick12"), Some("wtKick"));
        assert_eq!(stem("wtKick"), None);
        assert_eq!(stem("12"), None);
    }
}
