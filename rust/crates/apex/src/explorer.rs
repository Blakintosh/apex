//! The Explorer (AP-BRW): the install's GDTs as a tree (GDT → type → asset, collapsed by default, rows built only
//! for expanded groups), and a search box whose filters become chips. A name word switches to a flat list in search
//! rank with the match highlighted; filters alone keep the tree, narrowed to what matches.

use std::collections::HashSet;
use std::ops::Range;

use ap_model::chips::QueryChips;
use ap_model::query::{self, Matcher, QueryToken, TokenKind};
use ap_model::record::RecordId;
use titanium::prelude::*;

use crate::document::Document;

/// Auto-expand filtered groups when the hits are this few or fewer (AP-BRW).
const AUTO_EXPAND: usize = 2000;

#[derive(Clone, Debug)]
enum Row {
    Group { key: String, label: SharedString, depth: u8, count: usize },
    Asset { id: RecordId, depth: u8, suffix: Option<SharedString>, matched: Option<Range<usize>> },
}

pub struct Explorer {
    document: Option<Entity<Document>>,
    pub input: Entity<TextInput>,
    chips: QueryChips,
    rows: Vec<Row>,
    expanded: HashSet<String>,
    /// Groups expanded because a filter matched few enough; dropped when the filter changes.
    auto: HashSet<String>,
    pub selected: Option<RecordId>,
    /// "14 of 18,402 assets" while filtering; the cut-off note when the flat list was capped.
    pub count_line: SharedString,
    pub note: SharedString,
    _input_events: Subscription,
}

impl Explorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| text_input("Search assets", window, cx));
        let events = cx.subscribe_in(&input, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
            match event {
                TextInputEvent::Change => this.on_typed(window, cx),
                // Enter opens the top result as a kept tab (AP-BRW).
                TextInputEvent::PressEnter { .. } => {
                    if let Some(id) = this.first_asset() {
                        this.selected = Some(id);
                        cx.emit(Open { id, preview: false });
                    }
                }
                _ => {}
            }
        });
        Explorer {
            document: None,
            input,
            chips: QueryChips::new(),
            rows: Vec::new(),
            expanded: HashSet::new(),
            auto: HashSet::new(),
            selected: None,
            count_line: SharedString::default(),
            note: SharedString::default(),
            _input_events: events,
        }
    }

    pub fn set_document(&mut self, document: Entity<Document>, cx: &mut Context<Self>) {
        self.document = Some(document);
        self.rebuild(cx);
    }

    /// The chips for the search box: (label, "Remove {raw}").
    pub fn chips(&self) -> Vec<Chip> {
        self.chips.chips().iter().map(|c| Chip::new(c.label(), c.remove_name())).collect()
    }

    fn on_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.chips.set_words(&text);
        if self.chips.strip_finished_filters() {
            // A finished filter became a chip: the box keeps only the words.
            let words = self.chips.words().to_string();
            self.input.update(cx, |input, cx| input.set_value(words, window, cx));
        }
        self.auto.clear();
        self.rebuild(cx);
    }

    pub fn chip_event(&mut self, event: ChipEvent, window: &mut Window, cx: &mut Context<Self>) {
        let changed = match event {
            ChipEvent::Remove(i) => self.chips.remove(i),
            ChipEvent::Clear => self.chips.clear(),
            // Down from the search box moves into the results, on the first asset (AP-BRW).
            ChipEvent::FocusOut => {
                focus_tree("explorer", window, cx);
                if let Some(id) = self.first_asset() {
                    self.selected = Some(id);
                    cx.emit(Open { id, preview: true });
                }
                false
            }
        };
        if changed {
            self.auto.clear();
            self.rebuild(cx);
        }
    }

    /// The first asset row, in the order shown.
    fn first_asset(&self) -> Option<RecordId> {
        self.rows.iter().find_map(|r| match r {
            Row::Asset { id, .. } => Some(*id),
            Row::Group { .. } => None,
        })
    }

    fn tokens(&self) -> Vec<QueryToken> {
        query::parse(&self.chips.query())
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.note = SharedString::default();
        let Some(document) = self.document.clone() else { return };
        let doc = document.read(cx);
        let tokens = self.tokens();
        let total = doc.store.records().count();
        if tokens.is_empty() {
            self.count_line = format!("{} assets", query::group_thousands(total)).into();
            self.build_tree(doc, None);
        } else if !query::first_name_word(&tokens).is_empty() {
            self.build_flat(doc, &tokens, total);
        } else {
            let mut matcher = Matcher::new(&tokens);
            let hits: HashSet<RecordId> = doc.store.records().map(|(id, _)| id).filter(|&id| matcher.matches(&doc.view(id))).collect();
            self.count_line = format!("{} of {} assets", query::group_thousands(hits.len()), query::group_thousands(total)).into();
            self.build_tree(doc, Some(&hits));
        }
        cx.notify();
    }

    fn is_open(&self, key: &str) -> bool {
        self.expanded.contains(key) || self.auto.contains(key)
    }

    /// GDT → type → asset. A GDT holding one type lists its assets directly with the type as a faint suffix.
    fn build_tree(&mut self, doc: &Document, hits: Option<&HashSet<RecordId>>) {
        let auto = hits.is_some_and(|h| h.len() <= AUTO_EXPAND);
        let mut rows = Vec::new();
        for (gid, gdt) in doc.store.gdts() {
            let assets: Vec<RecordId> = gdt.assets().iter().copied().filter(|id| hits.is_none_or(|h| h.contains(id))).collect();
            if hits.is_some() && assets.is_empty() {
                continue;
            }
            let key = format!("g:{}", gdt.name());
            if auto {
                self.auto.insert(key.clone());
            }
            let label: SharedString = gdt.file_name().trim_end_matches(".gdt").to_string().into();
            rows.push(Row::Group { key: key.clone(), label, depth: 0, count: assets.len() });
            if !self.is_open(&key) {
                continue;
            }
            let mut types: Vec<&str> = assets.iter().map(|&id| doc.store.record(id).type_name()).collect();
            types.sort_unstable();
            types.dedup();
            if types.len() <= 1 {
                rows.extend(assets.iter().map(|&id| Row::Asset {
                    id,
                    depth: 1,
                    suffix: Some(doc.store.record(id).type_name().to_string().into()),
                    matched: None,
                }));
                continue;
            }
            for kind in types {
                let of_kind: Vec<RecordId> = assets.iter().copied().filter(|&id| doc.store.record(id).type_name() == kind).collect();
                let tkey = format!("t:{}:{}", gdt.name(), kind);
                if auto {
                    self.auto.insert(tkey.clone());
                }
                rows.push(Row::Group { key: tkey.clone(), label: kind.to_string().into(), depth: 1, count: of_kind.len() });
                if self.is_open(&tkey) {
                    rows.extend(of_kind.into_iter().map(|id| Row::Asset { id, depth: 2, suffix: None, matched: None }));
                }
            }
            let _ = gid;
        }
        self.rows = rows;
    }

    /// A name search: every hit in search rank, the GDT's short name as a suffix, the first name word highlighted.
    fn build_flat(&mut self, doc: &Document, tokens: &[QueryToken], total: usize) {
        let word = query::first_name_word(tokens).to_string();
        let mut matcher = Matcher::new(tokens);
        let views: Vec<_> = doc.store.records().map(|(id, _)| doc.view(id)).filter(|v| matcher.matches(v)).collect();
        let hits = views.len();
        let groups = vec![views.iter().collect::<Vec<_>>()];
        let ranked = query::rank_results(&groups, None, &word);
        self.count_line = format!("{} of {} assets", query::group_thousands(hits), query::group_thousands(total)).into();
        self.note = ranked.note.into();
        self.rows = ranked
            .rows
            .iter()
            .map(|v| {
                let name = doc.store.record(v.id).name();
                let matched = find_ci(name, &word);
                let gdt = doc.store.gdt(doc.store.record(v.id).gdt()).file_name().trim_end_matches(".gdt").to_string();
                Row::Asset { id: v.id, depth: 0, suffix: Some(gdt.into()), matched }
            })
            .collect();
        let _ = TokenKind::Name;
    }

    /// Applies a tree event; returns the asset to open and whether as the preview tab (a click) or kept (Enter or a
    /// double-click).
    pub fn handle(&mut self, event: TreeEvent, cx: &mut Context<Self>) -> Option<(RecordId, bool)> {
        let preview = !matches!(event, TreeEvent::Activate { .. });
        let index = match event {
            TreeEvent::Select { index, .. } | TreeEvent::Activate { index } | TreeEvent::ToggleGroup { index } => index,
            TreeEvent::Check { .. } => return None,
        };
        match self.rows.get(index).cloned() {
            Some(Row::Group { key, .. }) => {
                if self.is_open(&key) {
                    self.expanded.remove(&key);
                    self.auto.remove(&key);
                } else {
                    self.expanded.insert(key);
                }
                self.rebuild(cx);
                None
            }
            Some(Row::Asset { id, .. }) => {
                self.selected = Some(id);
                cx.notify();
                Some((id, preview))
            }
            None => None,
        }
    }
}

/// Where `needle` first occurs in `haystack`, ignoring ASCII case, as a byte range.
fn find_ci(haystack: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let h = haystack.to_ascii_lowercase();
    let at = h.find(&needle.to_ascii_lowercase())?;
    Some(at..at + needle.len())
}

/// The asset kind's colour dot: weapons, surfaces, effects and animation, sound.
pub fn kind_of(type_name: &str) -> Option<Kind> {
    let t = type_name.to_ascii_lowercase();
    if t.contains("weapon") || t.starts_with("attachment") || t == "camo" || t.contains("weaponcamo") {
        Some(Kind::A)
    } else if t == "material" || t == "image" || t.contains("xmodel") {
        Some(Kind::B)
    } else if t == "fx" || t.contains("xanim") || t.contains("anim") {
        Some(Kind::C)
    } else if t.contains("sound") || t.contains("alias") {
        Some(Kind::D)
    } else {
        None
    }
}

/// Open this asset: as the preview tab, or kept (AP-EDT).
pub struct Open {
    pub id: RecordId,
    pub preview: bool,
}

impl EventEmitter<Open> for Explorer {}

impl TreeSource for Explorer {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize, cx: &App) -> Option<TreeRow> {
        match self.rows.get(index)? {
            Row::Group { key, label, depth, count } => {
                Some(TreeRow::Group(TreeGroup::new(label.clone(), !self.is_open(key)).depth(*depth).count(*count)))
            }
            Row::Asset { id, depth, suffix, matched } => {
                let doc = self.document.as_ref()?.read(cx);
                let rec = doc.store.record(*id);
                let mut node = TreeNode::new(format!("r{}", id.index()), rec.name().to_string())
                    .depth(*depth)
                    .selected(self.selected == Some(*id));
                if let Some(kind) = kind_of(rec.type_name()) {
                    node = node.kind(kind);
                }
                if let Some(s) = suffix {
                    node = node.suffix(s.clone());
                }
                if let Some(m) = matched {
                    node = node.matched(m.clone());
                }
                Some(TreeRow::Node(node))
            }
        }
    }

    fn context_menu(&self, _index: usize, _cx: &App) -> Vec<MenuEntry> {
        Vec::new()
    }
}
