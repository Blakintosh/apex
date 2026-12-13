//! Reads `<dir>\<id>\extension.json` manifests (C# `ExtensionLoader`, AP-EXT-01 to 05). Tolerant by design: a manifest
//! that can't be read, isn't JSON or is for another `apexSchema` leaves out that extension alone; a bad field or section
//! leaves out that part; an unknown member is noted and ignored, so a manifest written for a newer Apex still loads what
//! this one knows. Never panics, and every message is the C#'s, word for word.

mod discovery;
pub use discovery::discover;
mod fields;
mod paths;
mod records;

use std::path::{Path, PathBuf};

use ap_gdf::ci::{CiMap, CiSet, cmp_ignore_case, eq_ignore_case};

use crate::json::{self, Node};
use crate::manifest::{Consumer, Diagnostic, Export, INI_SECTION, Manifest, Problem, SimulatorModuleRef};
use crate::rule::Rule;
use crate::text::{displayable, is_id, is_key, trim};

pub use paths::{check_module_path, is_link, resolve_in};

/// The manifest's file name.
pub const FILE_NAME: &str = "extension.json";

/// The manifest format this Apex reads. Additions stay within a version.
pub const SCHEMA_VERSION: i32 = 1;

/// Larger than any real manifest by far: a file this big is something else.
pub const MAX_BYTES: u64 = 1 << 20;

pub const MAX_VERSION_LENGTH: usize = 32;

/// What [`load_all`] found: the manifests in id order, and what it had to say in the order it was found.
#[derive(Debug, Default)]
pub struct Loaded {
    pub manifests: Vec<Manifest>,
    pub diagnostics: Vec<Diagnostic>,
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Every manifest under `dir` (one folder per extension), in id order. No folder is no extensions, silently.
pub fn load_all(dir: &Path) -> Loaded {
    let mut out = Loaded::default();
    if !dir.is_dir() {
        return out;
    }
    let mut folders: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect(),
        Err(e) => {
            out.diagnostics.push(Diagnostic {
                extension: file_name_of(dir),
                problem: Problem::Disabled,
                message: format!("Apex couldn't list the extensions folder ({e})."),
            });
            return out;
        }
    };
    folders.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
    load_folders(folders, &mut out, false);
    out.manifests.sort_by(|a, b| cmp_ignore_case(&a.id, &b.id));
    out
}

fn load_folders(folders: Vec<PathBuf>, out: &mut Loaded, managed: bool) {
    for folder in folders {
        let path = folder.join(FILE_NAME);
        if !path.is_file() {
            continue;
        }
        if is_link(&folder).unwrap_or(false) {
            // A link could point anywhere, and could be pointed elsewhere after the user was asked about its module.
            out.diagnostics.push(Diagnostic {
                extension: file_name_of(&folder),
                problem: Problem::Disabled,
                message: "its folder is a junction or symbolic link, which Apex doesn't follow for extensions, so it \
                          was left out. Copy the folder in instead."
                    .to_owned(),
            });
            continue;
        }
        let Some(m) = read_file(&path, &mut out.diagnostics, managed) else { continue };
        if out.manifests.iter().any(|x| eq_ignore_case(&x.id, &m.id)) {
            out.diagnostics.push(Diagnostic {
                extension: m.id.clone(),
                problem: Problem::Disabled,
                message: format!(
                    "{}\\{FILE_NAME} has the same id as another extension, so it was left out.",
                    file_name_of(&folder)
                ),
            });
            continue;
        }
        out.manifests.push(m);
    }
}

/// One manifest file, or `None` (and why, in `diagnostics`) when the extension is left out.
pub fn read(path: &Path, diagnostics: &mut Vec<Diagnostic>) -> Option<Manifest> {
    read_file(path, diagnostics, false)
}

fn read_file(path: &Path, diagnostics: &mut Vec<Diagnostic>, managed: bool) -> Option<Manifest> {
    let folder = path.parent().map(file_name_of).unwrap_or_else(|| path.to_string_lossy().into_owned());
    let disable = |diagnostics: &mut Vec<Diagnostic>, message: String| {
        diagnostics.push(Diagnostic { extension: folder.clone(), problem: Problem::Disabled, message });
    };
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_BYTES => {
            disable(diagnostics, format!("its {FILE_NAME} is over 1 MB, so it was left out."));
            return None;
        }
        Ok(_) => {}
        Err(e) => {
            disable(diagnostics, format!("Apex couldn't read its {FILE_NAME} ({e})."));
            return None;
        }
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            disable(diagnostics, format!("Apex couldn't read its {FILE_NAME} ({e})."));
            return None;
        }
    };
    parse_manifest(&bytes, path, diagnostics, managed)
}

/// A manifest from its bytes; `path` is where it lives (the folder name, the module's folder).
pub fn read_bytes(bytes: &[u8], path: &Path, diagnostics: &mut Vec<Diagnostic>) -> Option<Manifest> {
    parse_manifest(bytes, path, diagnostics, false)
}

fn parse_manifest(bytes: &[u8], path: &Path, diagnostics: &mut Vec<Diagnostic>, managed: bool) -> Option<Manifest> {
    let folder = path.parent().map(file_name_of).unwrap_or_else(|| path.to_string_lossy().into_owned());
    let text = json::text(bytes);
    let root = match json::parse(&text) {
        Ok(root) => root,
        Err(e) => {
            diagnostics.push(Diagnostic {
                extension: folder,
                problem: Problem::Disabled,
                message: format!("its {FILE_NAME} isn't valid JSON (line {}), so it was left out.", e.line + 1),
            });
            return None;
        }
    };
    let mut reader = Reader::new(folder, path.to_path_buf(), diagnostics);
    reader.manifest(&root, managed)
}

/// One manifest's reading: its notes (also the section tooltip) and the lists and keys read so far.
pub(crate) struct Reader<'d> {
    folder: String,
    path: PathBuf,
    source: String,
    notes: Vec<String>,
    diagnostics: &'d mut Vec<Diagnostic>,
    /// The record lists read so far: their pattern by stem. A flat key that is one of their numbered keys clashes.
    lists: CiMap<String>,
    /// Every name some list's stem is a numbered key of ("wtA" for a list wtA1#).
    list_stems_numbered: CiSet,
    /// Every name some flat field's key is a numbered key of ("wtA" for a field wtA12).
    keys_numbered: CiSet,
}

/// Each shorter name that `name` is a numbered key of: `wtA12` gives `wtA1` and `wtA`.
pub(crate) fn unnumbered(name: &str) -> impl Iterator<Item = &str> {
    let b = name.as_bytes();
    let mut i = b.len();
    std::iter::from_fn(move || {
        if i <= 1 || !b[i - 1].is_ascii_digit() {
            return None;
        }
        i -= 1;
        Some(&name[..i])
    })
}

impl<'d> Reader<'d> {
    fn new(folder: String, path: PathBuf, diagnostics: &'d mut Vec<Diagnostic>) -> Self {
        Reader {
            source: folder.clone(),
            folder,
            path,
            notes: Vec::new(),
            diagnostics,
            lists: CiMap::new(),
            list_stems_numbered: CiSet::new(),
            keys_numbered: CiSet::new(),
        }
    }

    pub(crate) fn note(&mut self, message: String) {
        self.notes.push(message.clone());
        self.diagnostics.push(Diagnostic { extension: self.source.clone(), problem: Problem::Note, message });
    }

    pub(crate) fn skip(&mut self, message: String) {
        self.notes.push(message.clone());
        self.diagnostics.push(Diagnostic { extension: self.source.clone(), problem: Problem::Skipped, message });
    }

    fn disable(&mut self, message: &str) -> Option<Manifest> {
        self.diagnostics.push(Diagnostic {
            extension: self.source.clone(),
            problem: Problem::Disabled,
            message: format!("{message} The extension was left out."),
        });
        None
    }

    /// JSON allows a member twice and Apex reads the last: say so rather than pick one silently.
    pub(crate) fn repeats(&mut self, e: &Node<'_>, place: &str) {
        let mut seen: Vec<&str> = Vec::new();
        for (name, _) in e.members() {
            if seen.contains(&name.as_str()) {
                self.note(format!("{place} names '{name}' more than once; Apex reads the last."));
            } else {
                seen.push(name);
            }
        }
    }

    /// Notes each member of `e` that `known` doesn't list.
    pub(crate) fn unknown(&mut self, e: &Node<'_>, known: &[&str], say: impl Fn(&str) -> String) {
        for (name, _) in e.members() {
            if !known.contains(&name.as_str()) {
                self.note(say(name));
            }
        }
    }

    /// A string member; anything else is noted ("{key}'s {name} isn't a string").
    pub(crate) fn string(&mut self, e: &Node<'_>, name: &str, key: &str) -> Option<String> {
        let v = e.get_set(name)?;
        match v.as_str() {
            Some(s) => Some(s.to_owned()),
            None => {
                self.note(format!("{key}'s {name} isn't a string, so it was ignored."));
                None
            }
        }
    }

    /// One line of manifest text Apex shows (a title, a notice).
    pub(crate) fn line(&mut self, e: &Node<'_>, name: &str, what: &str) -> Option<String> {
        let v = e.get_set(name)?;
        if let Some(s) = v.as_str() {
            let text = trim(&displayable(s, false)).to_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
        self.note(format!("{what} isn't a line of text, so it was ignored."));
        None
    }

    /// Shown, never written: made displayable (an emptied label falls back to the key).
    pub(crate) fn label(&mut self, e: &Node<'_>, key: &str) -> Option<String> {
        let s = self.string(e, "label", key)?;
        let label = trim(&displayable(&s, false)).to_owned();
        (!label.is_empty()).then_some(label)
    }

    pub(crate) fn description(&mut self, e: &Node<'_>, key: &str) -> Option<String> {
        self.string(e, "description", key).map(|s| displayable(&s, true))
    }

    pub(crate) fn boolean(&mut self, e: &Node<'_>, name: &str, place: &str) -> bool {
        let Some(v) = e.get_set(name) else { return false };
        match v.as_bool() {
            Some(b) => b,
            None => {
                self.note(format!("{place}: {name} isn't true or false, so it was ignored."));
                false
            }
        }
    }

    pub(crate) fn rule(&mut self, e: &Node<'_>, what: &str, consequence: &str) -> Option<Rule> {
        let v = e.get_set("visibleWhen")?;
        let Some(text) = v.as_str() else {
            self.skip(format!("{what} isn't a string, so {consequence}."));
            return None;
        };
        match Rule::parse(text) {
            Ok(rule) => Some(rule),
            Err(error) => {
                self.skip(format!("{what} isn't valid ({error}), so {consequence}."));
                None
            }
        }
    }

    /// The list `key` is a numbered key of, by its pattern.
    pub(crate) fn owner_list(&self, key: &str) -> Option<String> {
        for stem in unnumbered(key) {
            if let Some(pattern) = self.lists.get(stem)
                && crate::manifest::number_of(stem, key).is_some()
            {
                return Some(pattern.clone());
            }
        }
        None
    }

    fn manifest(&mut self, root: &Node<'_>, managed: bool) -> Option<Manifest> {
        if !root.is_object() {
            return self.disable(&format!("its {FILE_NAME} isn't a JSON object."));
        }
        let Some(schema) = root.get("apexSchema") else {
            return self
                .disable(&format!("its {FILE_NAME} has no apexSchema (this Apex reads apexSchema {SCHEMA_VERSION})."));
        };
        if schema.as_i32() != Some(SCHEMA_VERSION) {
            return self.disable(&format!(
                "it is written for apexSchema {}; this Apex reads apexSchema {SCHEMA_VERSION}.",
                schema.raw
            ));
        }
        let Some(id) = root.get("id").and_then(Node::as_str).filter(|id| is_id(id)).map(str::to_owned) else {
            return self.disable("its id is missing or isn't a plain name (letters, digits, '-', '_' or '.').");
        };
        self.source = id.clone();
        self.repeats(root, "its manifest");
        if !managed && !eq_ignore_case(&id, &self.folder) {
            self.note(format!("its folder is named {}, not {id}.", self.folder));
        }
        let version = self.version(root);

        let targets = self.targets(root);
        if targets.is_empty() {
            return self.disable("it targets no asset type.");
        }

        let mut enabled_by = None;
        if let Some(e) = root.get_set("enabledBy") {
            match e.as_str().filter(|f| is_key(f)) {
                Some(flag) => enabled_by = Some(flag.to_owned()),
                None => return self.disable(&format!("its enabledBy ({}) isn't a key name.", e.raw)),
            }
        }

        let Some(section_nodes) = root.get("sections").and_then(Node::as_array) else {
            return self.disable("it has no sections list.");
        };

        const KNOWN: &[&str] = &[
            "apexSchema",
            "id",
            "version",
            "targets",
            "enabledBy",
            "sections",
            "simulator",
            "title",
            "offNotice",
            "notice",
            "export",
            "consumer",
        ];
        self.unknown(root, KNOWN, |m| format!("Apex doesn't know the manifest member '{m}', so it was ignored."));

        let simulator = root.get_set("simulator").and_then(|e| self.simulator(e));
        let title = self.line(root, "title", "its title");
        let mut off_notice = self.line(root, "offNotice", "its offNotice");
        if off_notice.is_some() && enabled_by.is_none() {
            self.note("its offNotice needs an enabledBy key to say it is off, so it was ignored.".to_owned());
            off_notice = None;
        }
        let notice = self.line(root, "notice", "its notice");
        let consumer = root.get_set("consumer").and_then(|e| self.consumer(e));
        let export = root.get_set("export").and_then(|e| self.export(e));

        let mut keys = CiSet::new();
        let mut sections = Vec::new();
        for s in section_nodes {
            if let Some(section) = self.section(s, &id, &mut keys) {
                sections.push(section);
            }
        }
        if let Some(flag) = &enabled_by
            && !keys.contains(flag)
        {
            sections = fields::with_switch(sections, &id, flag);
            // Fixed from 0.4.4: the switch Apex adds is a field like any other, so a rule reading it isn't noted as
            // reading "a key that isn't one of its fields" (`ap_ext_fix_a_rule_reading_the_added_switch_is_not_noted`).
            keys.add(flag);
        }
        for section in &sections {
            self.check_section_reads(section, &keys);
        }

        Some(Manifest {
            id,
            version,
            title: title.unwrap_or_default(),
            off_notice,
            notice,
            consumer,
            export,
            path: self.path.clone(),
            targets,
            enabled_by,
            sections,
            notes: std::mem::take(&mut self.notes),
            simulator,
        })
    }

    fn version(&mut self, root: &Node<'_>) -> String {
        let Some(v) = root.get("version") else {
            self.note("it has no version.".to_owned());
            return String::new();
        };
        let Some(s) = v.as_str() else {
            self.note("its version isn't a string, so it was ignored.".to_owned());
            return String::new();
        };
        // Shown in the question before its module loads: one short line, nothing that could pass for Apex's words.
        let mut version = trim(&displayable(s, false)).to_owned();
        if json::utf16_len(&version) > MAX_VERSION_LENGTH {
            version = cut_utf16(&version, MAX_VERSION_LENGTH);
            self.note(format!(
                "its version is longer than {MAX_VERSION_LENGTH} characters, so only the first \
                 {MAX_VERSION_LENGTH} are shown."
            ));
        }
        version
    }

    fn targets(&mut self, root: &Node<'_>) -> Vec<String> {
        let mut targets = Vec::new();
        if let Some(items) = root.get("targets").and_then(Node::as_array) {
            for t in items {
                match t.as_str() {
                    Some(s) if !s.is_empty() => targets.push(s.to_owned()),
                    _ => self.note(format!("a target ({}) isn't a type name, so it was ignored.", t.raw)),
                }
            }
        }
        targets
    }

    /// Notes each key a section's rules read that is no field of the manifest (nor one of its lists' numbered keys).
    fn check_section_reads(&mut self, section: &crate::manifest::Section, keys: &CiSet) {
        self.check_reads(section.rule.as_ref(), &format!("section {}'s visibleWhen", section.title), keys);
        for f in &section.fields {
            self.check_reads(f.rule.as_ref(), &format!("{}'s visibleWhen", f.def.key), keys);
        }
        for r in &section.records {
            self.check_reads(r.rule.as_ref(), &format!("{}'s visibleWhen", r.def.key), keys);
        }
    }

    fn check_reads(&mut self, rule: Option<&Rule>, what: &str, keys: &CiSet) {
        let Some(rule) = rule else { return };
        let unread: Vec<String> =
            rule.keys().filter(|k| !keys.contains(k) && self.owner_list(k).is_none()).map(str::to_owned).collect();
        for key in unread {
            self.note(format!("{what} reads {key}, which isn't one of its fields, so it reads as empty."));
        }
    }

    fn consumer(&mut self, e: &Node<'_>) -> Option<Consumer> {
        if !e.is_object() {
            self.skip(format!("its consumer ({}) isn't an object, so it was left out.", e.short()));
            return None;
        }
        self.repeats(e, "its consumer");
        self.unknown(e, &["file", "contains", "alternateFile"], |m| {
            format!("Apex doesn't know the consumer member '{m}', so it was ignored.")
        });
        let file = self.string(e, "file", "its consumer");
        let Some(file) = file.filter(|f| resolve_in(Path::new(""), f).is_some()) else {
            self.skip(
                "its consumer's file isn't a path inside the install (relative, no .., no drive), so the consumer \
                 was left out."
                    .to_owned(),
            );
            return None;
        };
        let contains = self.string(e, "contains", "its consumer");
        let ok = contains.as_deref().is_some_and(|c| {
            !c.is_empty()
                && json::utf16_len(c) <= crate::consumer::MAX_TEXT_LENGTH
                && !c.chars().any(|ch| ch.is_control() || ch as u32 > 126)
        });
        let (true, Some(contains)) = (ok, contains) else {
            self.skip(
                "its consumer's contains isn't a short plain ASCII text to look for in that file, so the consumer \
                 was left out."
                    .to_owned(),
            );
            return None;
        };
        let alternate_file = e.get("alternateFile").and_then(Node::as_str)
            .filter(|name| resolve_in(Path::new(""), name).is_some()).map(str::to_owned);
        Some(Consumer { file, contains, alternate_file })
    }

    fn export(&mut self, e: &Node<'_>) -> Option<Export> {
        if !e.is_object() {
            self.skip(format!("its export ({}) isn't an object, so it was left out.", e.short()));
            return None;
        }
        self.repeats(e, "its export");
        self.unknown(e, &["format", "header", "command"], |m| {
            format!("Apex doesn't know the export member '{m}', so it was ignored.")
        });
        let format = self.string(e, "format", "its export");
        if format.as_deref() != Some(INI_SECTION) {
            self.skip(format!(
                "its export's format ({}) isn't {INI_SECTION}, so the export was left out.",
                format.as_deref().unwrap_or("none")
            ));
            return None;
        }
        // The header is written into a file the extension's own tools read: raw, but on one line.
        let header = self.string(e, "header", "its export");
        let Some(header) = header.filter(|h| !h.chars().any(char::is_control) && !trim(h).is_empty()) else {
            self.skip(
                "its export has no header (one line, such as [weapon:{asset}]), so the export was left out.".to_owned(),
            );
            return None;
        };
        let Some(command) = self.line(e, "command", "its export's command") else {
            self.skip("its export has no command (what Apex calls it), so the export was left out.".to_owned());
            return None;
        };
        Some(Export { format: INI_SECTION.to_owned(), header, command })
    }

    /// `simulator`: a bad path leaves out the module only; a module that isn't there yet is a note. A stat, never an
    /// open: nothing here reads or hashes the file.
    fn simulator(&mut self, e: &Node<'_>) -> Option<SimulatorModuleRef> {
        if !e.is_object() {
            self.skip(format!("its simulator ({}) isn't an object, so the preview module was left out.", e.short()));
            return None;
        }
        self.repeats(e, "its simulator");
        self.unknown(e, &["module", "kind", "bindings"], |m| format!("Apex doesn't know the simulator member '{m}', so it was ignored."));
        let Some(module) = e.get("module").and_then(Node::as_str).map(str::to_owned) else {
            self.skip("its simulator has no module path, so the preview module was left out.".to_owned());
            return None;
        };
        let folder = self.path.parent().map(Path::to_path_buf).unwrap_or_default();
        if let Some(problem) = check_module_path(&folder, &module) {
            self.skip(format!("its simulator module {module} {problem}, so the preview module was left out."));
            return None;
        }
        let full = paths::module_full_path(&folder, &module);
        if !full.is_file() {
            self.note(format!("its simulator module {module} isn't there; a preview that asks for it will say so."));
        }
        let kind = match e.get("kind") {
            None => Some("weapon-recoil".to_owned()),
            Some(value) => value.as_str().map(str::to_owned),
        };
        let mut bindings = std::collections::BTreeMap::new();
        if let Some(map) = e.get("bindings") {
            self.repeats(map, "its simulator bindings");
            for (name, value) in map.members() {
                if let Some(key) = value.as_str().filter(|key| is_key(key)) {
                    bindings.insert(name.clone(), key.to_owned());
                } else {
                    self.note(format!("Invalid simulator binding '{name}' was ignored."));
                }
            }
        }
        Some(SimulatorModuleRef { module, kind, bindings, full_path: full, folder })
    }
}

/// The first `max` UTF-16 units of `s` (a pair is never split).
pub(crate) fn cut_utf16(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in s.chars() {
        n += c.len_utf16();
        if n > max {
            break;
        }
        out.push(c);
    }
    out
}
