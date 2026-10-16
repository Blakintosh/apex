//! The search dropdown behind the box's button and Ctrl+Shift+F (AP-BRW-29): the Explorer's query in a box with its
//! results as you type. Enter opens the chosen one and leaves the Explorer alone; Ctrl+Enter gives the Explorer the
//! query, where it stays until cleared; Esc drops it.

use ap_model::query::{self, Matcher};
use ap_model::record::RecordId;
use titanium::prelude::*;

use super::{Explorer, NO_MATCH, glyph_of, kind_of};
use crate::document::Document;
use crate::workbench::Workbench;

/// The keys the dropdown answers to, written the way every hint in Apex writes them: the key, then what it does.
pub const HINT: &str = "↑↓ Choose · Enter Open · Ctrl+Enter";

struct SearchMenu {
    explorer: Entity<Explorer>,
    bench: WeakEntity<Workbench>,
    document: Entity<Document>,
    rows: Vec<RecordId>,
    total: usize,
}

/// Opens the dropdown over the window, on the Explorer's query. Deferred a beat, so a command that opens it from inside
/// the workbench's own update can still read the workbench.
pub fn open(explorer: &Entity<Explorer>, bench: &Entity<Workbench>, window: &mut Window, cx: &mut App) {
    let (explorer, bench) = (explorer.clone(), bench.clone());
    window.defer(cx, move |window, cx| {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let Some(document) = bench.read(cx).document.clone() else { return };
        // A space after what is there, so the next word typed is a new one.
        let mut initial = explorer.read(cx).query_text();
        if !initial.is_empty() {
            initial.push(' ');
        }
        let source = cx.new(|_| SearchMenu { explorer, bench: bench.downgrade(), document, rows: Vec::new(), total: 0 });
        titanium::overlay::open_palette_with(source, initial, window, cx);
    });
}

impl PaletteSource for SearchMenu {
    fn items(&mut self, text: &str, cx: &mut App) -> Vec<PaletteItem> {
        let mut tokens = query::parse(text);
        self.explorer.read(cx).existing.mark(&mut tokens);
        let doc = self.document.read(cx);
        let mut matcher = Matcher::new(&tokens);
        let views: Vec<_> = doc.store.records().map(|(id, _)| doc.view(id)).filter(|v| matcher.matches(v)).collect();
        let groups = vec![views.iter().collect::<Vec<_>>()];
        let (top, total) = query::menu_top(&groups, query::first_name_word(&tokens));
        self.total = total;
        self.rows = top.iter().map(|v| v.id).collect();
        top.iter()
            .map(|v| {
                let rec = doc.store.record(v.id);
                let gdt = query::short_gdt(doc.store.gdt(rec.gdt()).name());
                PaletteItem {
                    title: rec.name().to_owned().into(),
                    detail: format!("{} · {gdt}", rec.type_name()).into(),
                    mono: true,
                    glyph: Some(glyph_of(rec.type_name()).into()),
                    glyph_kind: kind_of(rec.type_name()),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(&id) = self.rows.get(index) else { return };
        self.bench.update(cx, |b, cx| b.open_asset(id, false, window, cx)).ok();
    }

    fn accept_query(&mut self, text: &str, window: &mut Window, cx: &mut App) -> bool {
        let text = text.trim().to_owned();
        self.explorer.update(cx, |e, cx| e.set_query(&text, window, cx));
        true
    }

    fn closed(&mut self, window: &mut Window, cx: &mut App) {
        if !titanium::overlay::is_dialog_open(window, cx) {
            self.bench.update(cx, |b, cx| b.refocus(window, cx)).ok();
        }
    }

    fn placeholder(&self) -> SharedString {
        "Name, or type: gdt: prop: is:".into()
    }

    fn label(&self) -> SharedString {
        "Search assets".into()
    }

    fn footer(&self, _: &str, items: &[PaletteItem]) -> SharedString {
        if items.is_empty() {
            return NO_MATCH.into();
        }
        format!("{}  ·  {HINT}", query::menu_count_text(self.total)).into()
    }
}
