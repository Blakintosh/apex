//! New asset (Ctrl+N) and New GDT (Ctrl+Shift+N) (AP-BRW-34, AP-BRW-35, AP-BRW-36): a name that is sanitised as it is
//! typed, and for an asset its type and the GDT it goes in. The GDT is a search over a short list (a thousand files
//! make a drop-down useless): short names first, the target, the last used and the open asset's on top.

use ap_model::query;
use ap_model::record::GdtId;
use ap_model::store::{UNKNOWN_TYPE, sanitize_identifier};
use titanium::prelude::*;

use super::refocus;
use crate::commands::Command;
use crate::workbench::Workbench;

const HINT: &str = "Lowercase letters, digits and underscores. A space types an underscore.";

struct GdtRow {
    id: GdtId,
    name: String,
    short: String,
    folder: String,
    count: usize,
    last: bool,
}

/// What a confirmed dialog asks for.
enum Request {
    Gdt { name: String },
    Asset { name: String, type_name: String, gdt: GdtId },
}

struct NewDialog {
    is_gdt: bool,
    name: Entity<TextInput>,
    types: Vec<String>,
    type_field: Option<Entity<ChoiceField>>,
    type_at: Option<usize>,
    list: Option<Entity<PickList>>,
    all: Vec<GdtRow>,
    /// Indices into `all` the search leaves, in the order shown.
    matches: Vec<usize>,
    /// The highlighted GDT, an index into `all`.
    chosen: Option<usize>,
    error: Option<SharedString>,
    document: Entity<crate::document::Document>,
    _subs: Vec<Subscription>,
}

impl NewDialog {
    fn new(
        is_gdt: bool,
        target: Option<GdtId>,
        bench: &Workbench,
        document: Entity<crate::document::Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| text_input("Name", window, cx));
        let mut subs =
            vec![cx.subscribe_in(&name, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Change) {
                    this.name_typed(window, cx);
                }
            })];
        let mut dialog = NewDialog {
            is_gdt,
            name,
            types: Vec::new(),
            type_field: None,
            type_at: None,
            list: None,
            all: Vec::new(),
            matches: Vec::new(),
            chosen: None,
            error: None,
            document,
            _subs: Vec::new(),
        };
        if !is_gdt {
            dialog.fill_types(bench, cx);
            let options: Vec<ChoiceOption> = dialog.types.iter().map(|t| ChoiceOption::new(t.clone())).collect();
            let at = dialog.type_at;
            let field = cx.new(|cx| {
                let mut f = ChoiceField::new("Type", options, at, window, cx);
                f.set_boxed(true, cx);
                f
            });
            subs.push(cx.subscribe_in(&field, window, |this: &mut Self, _, ChoiceEvent::Pick(i), window, cx| {
                this.type_at = Some(*i);
                this.error = None;
                window.refresh();
                cx.notify();
            }));
            dialog.type_field = Some(field);
            dialog.fill_gdts(target, bench, cx);
            let items = dialog.items();
            let chosen_row = dialog.chosen.and_then(|c| dialog.matches.iter().position(|m| *m == c));
            let list = cx.new(|cx| {
                let mut l = PickList::new("GDT", "Search GDTs", window, cx);
                l.set_items(items, chosen_row, cx);
                l
            });
            subs.push(cx.subscribe_in(&list, window, |this: &mut Self, list, event: &PickListEvent, window, cx| {
                match event {
                    PickListEvent::Query(text) => this.filter(text, list, cx),
                    PickListEvent::Picked(i) => this.chosen = this.matches.get(*i).copied(),
                }
                this.error = None;
                window.refresh();
                cx.notify();
            }));
            dialog.list = Some(list);
        }
        dialog._subs = subs;
        dialog
    }

    /// Every type with assets, the busiest first (the order every type picker uses); the open asset's type is the
    /// default, else a weapon type, else the first.
    fn fill_types(&mut self, bench: &Workbench, cx: &App) {
        let doc = self.document.read(cx);
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for (_, rec) in doc.store.records() {
            if !rec.type_name().eq_ignore_ascii_case(UNKNOWN_TYPE) {
                *counts.entry(rec.type_name()).or_default() += 1;
            }
        }
        let mut types: Vec<(&str, usize)> = counts.into_iter().collect();
        types.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        self.types = types.into_iter().map(|t| t.0.to_owned()).collect();
        let open = bench.tabs.active_id().map(|id| doc.store.record(id).type_name().to_owned());
        self.type_at = open
            .and_then(|t| self.types.iter().position(|x| x.eq_ignore_ascii_case(&t)))
            .or_else(|| self.types.iter().position(|t| ap_model::store::is_weapon_type(t)))
            .or(if self.types.is_empty() { None } else { Some(0) });
    }

    /// Every GDT in the order the list offers them with nothing typed: the target, the last used, the Explorer's and
    /// the open asset's first, then by short name.
    fn fill_gdts(&mut self, target: Option<GdtId>, bench: &Workbench, cx: &App) {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let last = doc.nav.last_gdt.as_deref().and_then(|n| store.find_gdt(n));
        let explorer = bench.explorer.read(cx).paste_target(cx);
        let active = bench.tabs.active_id().map(|id| store.record(id).gdt());
        let target = target.or(last).or(active);
        let mut order: Vec<GdtId> = Vec::new();
        for g in [target, last, explorer, active].into_iter().flatten() {
            if store.gdts().any(|(id, _)| id == g) && !order.contains(&g) {
                order.push(g);
            }
        }
        let mut rest: Vec<(GdtId, String)> = store
            .gdts()
            .filter(|(id, _)| !order.contains(id))
            .map(|(id, g)| (id, query::short_gdt(g.name()).to_owned()))
            .collect();
        rest.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(&a.1, &b.1));
        order.extend(rest.into_iter().map(|r| r.0));
        self.all = order
            .into_iter()
            .map(|id| {
                let g = store.gdt(id);
                GdtRow {
                    id,
                    name: g.name().to_owned(),
                    short: query::short_gdt(g.name()).to_owned(),
                    folder: query::gdt_folder(g.name()).to_owned(),
                    count: g.assets().len(),
                    last: Some(id) == last,
                }
            })
            .collect();
        self.matches = (0..self.all.len()).collect();
        self.chosen = target.and_then(|t| self.all.iter().position(|r| r.id == t)).or(if self.all.is_empty() {
            None
        } else {
            Some(0)
        });
    }

    fn items(&self) -> Vec<PickItem> {
        self.matches
            .iter()
            .map(|&i| {
                let r = &self.all[i];
                let count = if r.count == 1 {
                    "1 asset".to_owned()
                } else {
                    format!("{} assets", query::group_thousands(r.count))
                };
                PickItem {
                    title: r.short.clone().into(),
                    folder: r.folder.clone().into(),
                    detail: if r.last { format!("last used · {count}") } else { count }.into(),
                    label: r.name.clone().into(),
                }
            })
            .collect()
    }

    /// The search narrows the list; the highlight stays on its GDT while that still matches, else it goes to the best
    /// match, so Enter after typing puts the asset where the user was looking.
    fn filter(&mut self, text: &str, list: &Entity<PickList>, cx: &mut Context<Self>) {
        self.matches =
            gdt_matches(&self.all.iter().map(|r| (r.short.as_str(), r.name.as_str())).collect::<Vec<_>>(), text);
        if self.chosen.is_none_or(|c| !self.matches.contains(&c)) {
            self.chosen = self.matches.first().copied();
        }
        let items = self.items();
        let at = self.chosen.and_then(|c| self.matches.iter().position(|m| *m == c));
        list.update(cx, |l, cx| {
            l.set_empty_text(format!("No GDT is named like “{}”.", text.trim()));
            l.set_items(items, at, cx);
        });
    }

    /// The name is sanitised as it is typed (AP-BRW-34), and a name that is taken says so at once.
    fn name_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value().to_string();
        let clean = sanitize_identifier(&typed, self.is_gdt);
        if clean != typed {
            let c = clean.clone();
            self.name.update(cx, |i, cx| i.set_value(c, window, cx));
        }
        let store = &self.document.read(cx).store;
        self.error =
            if self.is_gdt { store.new_gdt_problem(&clean) } else { store.new_asset_problem(&clean) }.map(Into::into);
        window.refresh();
        cx.notify();
    }

    /// Checks everything the way Create does; the error stays in the dialog.
    fn validate(&mut self, cx: &mut Context<Self>) -> Option<Request> {
        let name = self.name.read(cx).value().trim().to_owned();
        let store = &self.document.read(cx).store;
        let fail = |this: &mut Self, text: String, cx: &mut Context<Self>| {
            this.error = Some(text.into());
            cx.notify();
            None
        };
        if name.is_empty() {
            let what = if self.is_gdt { "GDT" } else { "asset" };
            return fail(self, format!("Type a name for the {what}."), cx);
        }
        if let Some(problem) = if self.is_gdt { store.new_gdt_problem(&name) } else { store.new_asset_problem(&name) } {
            return fail(self, problem, cx);
        }
        if self.is_gdt {
            return Some(Request::Gdt { name });
        }
        let Some(type_name) = self.type_at.and_then(|i| self.types.get(i)).cloned() else {
            return fail(self, "Pick a type.".into(), cx);
        };
        let Some(gdt) = self.chosen.and_then(|c| self.all.get(c)).map(|r| r.id) else {
            let query = self.list.as_ref().map(|l| l.read(cx).query(cx)).unwrap_or_default();
            let text = if self.matches.is_empty() {
                format!("No GDT is named like “{}”.", query.trim())
            } else {
                "Pick a GDT.".into()
            };
            return fail(self, text, cx);
        };
        self.error = None;
        Some(Request::Asset { name, type_name, gdt })
    }
}

/// The GDTs a search leaves, as indices into `all` (short name, full name): exact, starts with, contains, shorter
/// first, then in list order; a name that only the folder contains comes after them all (C# `OnNewGdtFilterChanged`).
fn gdt_matches(all: &[(&str, &str)], text: &str) -> Vec<usize> {
    let q = text.trim();
    if q.is_empty() {
        return (0..all.len()).collect();
    }
    let mut ranked: Vec<((u8, usize), usize)> = all
        .iter()
        .enumerate()
        .filter_map(|(order, (short, name))| {
            query::name_rank(short, q)
                .or_else(|| name.to_lowercase().contains(&q.to_lowercase()).then(|| (3, short.encode_utf16().count())))
                .map(|r| (r, order))
        })
        .collect();
    ranked.sort_by_key(|r| (r.0, r.1));
    ranked.into_iter().map(|r| r.1).collect()
}

impl Workbench {
    /// New asset (Ctrl+N), going in `gdt` when it is given.
    pub(crate) fn open_new_asset(&mut self, gdt: Option<GdtId>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new(false, gdt, window, cx);
    }

    /// New GDT (Ctrl+Shift+N).
    pub(crate) fn open_new_gdt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new(true, None, window, cx);
    }

    fn open_new(&mut self, is_gdt: bool, gdt: Option<GdtId>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let state = cx.new(|cx| NewDialog::new(is_gdt, gdt, self, document, window, cx));
        let bench = cx.entity();
        let focus = state.read(cx).name.clone();
        window.defer(cx, move |window, cx| focus.update(cx, |i, cx| i.focus(window, cx)));
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let mut body = vstack()
                .gap(Space::S3)
                .child(text(Text::Body, HINT).fg(Fg::Muted))
                .child(Field::new("Name", TextField::new(&s.name).mono()));
            if let (Some(type_field), Some(list)) = (&s.type_field, &s.list) {
                body = body.child(Field::new("Type", type_field.clone())).child(Field::new("GDT", list.clone()));
            }
            let title = if s.is_gdt { "New GDT" } else { "New asset" };
            let (state, bench) = (state.clone(), bench.clone());
            let back = bench.clone();
            DialogSpec::new(title, body, Verb::new("Create"), move |window, cx| {
                let Some(request) = state.update(cx, |s, cx| s.validate(cx)) else {
                    window.refresh();
                    return;
                };
                titanium::overlay::close_dialog(window, cx);
                bench.update(cx, |b, cx| b.create(request, window, cx));
            })
            .error(s.error.clone())
            .on_close(refocus(&back))
        });
    }

    fn create(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            Request::Gdt { name } => {
                let file = if name.to_lowercase().ends_with(".gdt") { name.clone() } else { format!("{name}.gdt") };
                match self.edit(cx, |s| s.create_gdt(&file, true)) {
                    Some(Ok(gdt)) => {
                        self.remember_gdt(gdt, cx);
                        self.follow_store(cx);
                        self.set_note(
                            format!(
                                "Created {file}. New asset ({}) adds assets to it.",
                                Command::NewAsset.gesture_text()
                            )
                            .into(),
                            cx,
                        );
                    }
                    Some(Err(e)) => self.alert("Can't create the GDT", e, window, cx),
                    None => {}
                }
            }
            Request::Asset { name, type_name, gdt } => {
                match self.edit(cx, |s| s.create_asset(&name, &type_name, gdt)) {
                    Some(Ok(id)) => {
                        self.remember_gdt(gdt, cx);
                        self.follow_store(cx);
                        self.open_asset(id, false, window, cx);
                        let short = self
                            .document
                            .as_ref()
                            .map(|d| query::short_gdt(d.read(cx).store.gdt(gdt).name()).to_owned())
                            .unwrap_or_default();
                        self.set_note(format!("Created {name} in {short}").into(), cx);
                    }
                    Some(Err(e)) => self.alert("Can't create the asset", e, window, cx),
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_34_names_are_lowercased_with_spaces_and_dashes_as_underscores() {
        assert_eq!(sanitize_identifier("My Cool-Gun 2!", false), "my_cool_gun_2");
        assert_eq!(sanitize_identifier("ZM/Guns.v2", false), "zmgunsv2");
        assert_eq!(sanitize_identifier("zm_Guns.gdt", true), "zm_guns.gdt");
    }

    #[test]
    fn ap_brw_35_the_gdt_search_ranks_exact_then_prefix_then_contains_then_the_folder() {
        let all = [
            ("zm_weapons", "source_data/zm_weapons.gdt"),
            ("weapons", "source_data/weapons.gdt"),
            ("weapons_zm", "source_data/weapons_zm.gdt"),
            ("camos", "source_data/weapons/camos.gdt"),
            ("fx", "source_data/fx.gdt"),
        ];
        assert_eq!(gdt_matches(&all, ""), vec![0, 1, 2, 3, 4]);
        // exact, then starts with, then contains; the folder match (camos) comes last.
        assert_eq!(gdt_matches(&all, "weapons"), vec![1, 2, 0, 3]);
        assert_eq!(gdt_matches(&all, "  fx "), vec![4]);
        assert!(gdt_matches(&all, "nope").is_empty());
    }
}
