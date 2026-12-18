//! An asset's links (AP-EDT-27): the assets it uses, the ones that use it, and its family. Each is a list in a dialog,
//! opened from the header's More actions menu; a row opens the asset it names.

use std::rc::Rc;

use ap_gdf::PropertyKind;
use ap_model::lines::{self, LineShape};
use ap_model::record::RecordId;
use titanium::prelude::*;

use super::widgets::{FieldKind, kind_of};
use super::{AssetEditor, EditorEvent};

/// The most links a list draws (C# draws up to 200 a list).
const MAX_LINKS: usize = 200;

pub(super) const USES_EMPTY: &str = "This asset references no other assets.";
pub(super) const USED_BY_EMPTY: &str = "No opened or loaded asset references this one.";
pub(super) const FAMILY_EMPTY: &str = "No parent template and no derived assets.";

/// Which of an asset's three lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Which {
    Uses,
    UsedBy,
    Family,
}

impl Which {
    /// The list's name: its menu item (with "…") and its dialog's title.
    pub(super) fn title(self) -> &'static str {
        match self {
            Which::Uses => "Uses",
            Which::UsedBy => "Used by",
            Which::Family => "Family",
        }
    }

    /// What the dialog says when the list is empty.
    pub(super) fn empty(self) -> &'static str {
        match self {
            Which::Uses => USES_EMPTY,
            Which::UsedBy => USED_BY_EMPTY,
            Which::Family => FAMILY_EMPTY,
        }
    }
}

/// One asset a list links to.
#[derive(Clone)]
struct Link {
    name: String,
    /// Why it's listed: the property naming it, "Parent", "Derived".
    via: String,
    id: Option<RecordId>,
    /// A shipped asset's Uses row: where it leads (stock/panel.rs).
    stock: Option<crate::stock::panel::UseTarget>,
}

impl AssetEditor {
    /// The assets this one names in its references and material lists.
    fn uses(&self, cx: &App) -> Vec<Link> {
        let store = &self.document.read(cx).store;
        // ── Stock (stock/): a shipped asset's Uses are what the helper's walk found it referencing ──
        if let Some(panel) = &self.stock {
            return panel
                .uses
                .iter()
                .map(|u| Link { name: u.name.clone(), via: format!("{} · {}", u.kind, u.zone), id: None, stock: Some(u.target.clone()) })
                .collect();
        }
        let mut uses = Vec::new();
        for (i, (p, st)) in self.form.props.iter().zip(&self.states).enumerate() {
            if st.hidden || st.value.is_empty() {
                continue;
            }
            let names: Vec<(String, &str)> = match kind_of(&p.def) {
                FieldKind::Ref => vec![(st.value.clone(), p.def.ref_type.as_str())],
                // Once the model's surfaces are read, a skinOverride uses what its slots draw: a line for a surface the
                // model lacks overrides nothing.
                FieldKind::Lines if self.surfaces.contains_key(&i) && lines::shape_of(&p.def) == LineShape::SkinOverride => self
                    .slots_of(i, &st.value, cx)
                    .into_iter()
                    .filter(|s| !s.hidden())
                    .filter_map(|s| s.replacement.map(|r| (r.to_string(), "material")))
                    .collect(),
                FieldKind::Lines => {
                    let shape = lines::shape_of(&p.def);
                    lines::items(&st.value)
                        .into_iter()
                        .filter_map(|l| lines::material_of(l, shape))
                        .map(|m| (m.to_owned(), "material"))
                        .collect()
                }
                _ => Vec::new(),
            };
            for (name, ref_type) in names {
                if uses.iter().any(|l: &Link| l.name.eq_ignore_ascii_case(&name)) {
                    continue;
                }
                let id = store.find_typed(ref_type, &name);
                uses.push(Link { name, via: p.def.label.clone(), id, stock: None });
            }
        }
        uses
    }

    /// The loaded assets naming this one, among those Apex has read (it scans every one of them).
    fn used_by(&self, cx: &App) -> Vec<Link> {
        let store = &self.document.read(cx).store;
        if self.stock.is_some() {
            return Vec::new();
        }
        let name = store.record(self.id).name();
        let mut used_by = Vec::new();
        for (id, other) in store.records() {
            if id == self.id || !other.is_materialized() {
                continue;
            }
            let Some(schema) = store.schema(other.type_name()) else { continue };
            for (k, v) in store.values(id).iter() {
                let refers = schema.find(k).is_some_and(|d| d.kind == PropertyKind::AssetRef) && ap_gdt::edits::eq_ignore_case(v, name);
                if refers {
                    used_by.push(Link { name: other.name().to_owned(), via: k.to_owned(), id: Some(id), stock: None });
                    break;
                }
            }
        }
        used_by
    }

    /// Its parent chain and the assets derived from it.
    fn family(&self, cx: &App) -> Vec<Link> {
        let store = &self.document.read(cx).store;
        if self.stock.is_some() {
            return Vec::new();
        }
        let rec = store.record(self.id);
        let mut family: Vec<Link> = store
            .ancestors(self.id)
            .into_iter()
            .map(|a| Link { name: store.record(a).name().to_owned(), via: "Parent".into(), id: Some(a), stock: None })
            .collect();
        if let Some(missing) = rec.parent().filter(|_| self.header.parent_missing) {
            family.push(Link { name: missing.to_owned(), via: "Parent".into(), id: None, stock: None });
        }
        family.extend(store.derivers_of(rec.name()).iter().map(|&d| Link {
            name: store.record(d).name().to_owned(),
            via: "Derived".into(),
            id: Some(d),
            stock: None,
        }));
        family
    }

    /// Opens `which` list as a dialog. A row opens the asset it names and closes the dialog.
    pub(super) fn show_links(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let links = Rc::new(match which {
            Which::Uses => self.uses(cx),
            Which::UsedBy => self.used_by(cx),
            Which::Family => self.family(cx),
        });
        // A shipped asset whose references the helper could not walk says why its Uses are empty.
        let note: Option<SharedString> =
            self.stock.as_ref().filter(|p| which == Which::Uses && links.is_empty() && !p.uses_note.is_empty()).map(|p| p.uses_note.clone().into());
        let title = format!("{}: {}", which.title(), self.header.name);
        let subtitle = match links.len() {
            1 => "1 asset".to_owned(),
            n => format!("{} assets", ap_model::query::group_thousands(n)),
        };
        let editor = cx.entity();
        titanium::overlay::open_dialog(window, cx, move |_, _| {
            DialogSpec::message(title.clone(), link_list(which, &links, note.clone(), &editor), "Close").subtitle(subtitle.clone())
        });
    }
}

/// The rows of one list: the asset's name, why it is listed, and "Missing" on a name no loaded GDT has.
fn link_list(which: Which, links: &Rc<Vec<Link>>, note: Option<SharedString>, editor: &Entity<AssetEditor>) -> AnyElement {
    let mut list = vstack().gap(Space::S0_5);
    if links.is_empty() {
        list = list.child(text(Text::Body, which.empty()).fg(Fg::Subtle));
    }
    // A popular material can be used by hundreds; the first 200 are enough to follow.
    for (k, link) in links.iter().take(MAX_LINKS).enumerate() {
        let mut row = ListRow::new((SharedString::from(format!("link-{}", which.title())), k), link.name.clone()).mono().detail(link.via.clone()).compact();
        match (link.id, &link.stock) {
            (None, Some(target)) => {
                let (editor, target) = (editor.clone(), target.clone());
                row = row.on_click(move |window, cx| {
                    titanium::overlay::close_dialog(window, cx);
                    editor.update(cx, |_, cx| cx.emit(EditorEvent::OpenStock(target.clone())));
                });
            }
            (Some(id), _) => {
                let editor = editor.clone();
                row = row.on_click(move |window, cx| {
                    titanium::overlay::close_dialog(window, cx);
                    editor.update(cx, |_, cx| cx.emit(EditorEvent::Open(id)));
                });
            }
            (None, None) => row = row.trailing(Badge::new("Missing").intent(Intent::Danger)),
        }
        list = list.child(row);
    }
    if links.len() > MAX_LINKS {
        list = list.child(text(Text::Caption, format!("{} more not shown.", links.len() - MAX_LINKS)).fg(Fg::Subtle));
    }
    if let Some(note) = note {
        list = list.child(text(Text::Caption, note).fg(Fg::Subtle));
    }
    vstack().max_height(ListHeight::Medium).scroll("asset-links").child(list).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_edt_27_the_three_lists_and_their_empty_sentences() {
        assert_eq!(Which::Uses.title(), "Uses");
        assert_eq!(Which::UsedBy.title(), "Used by");
        assert_eq!(Which::Family.title(), "Family");
        assert_eq!(Which::Uses.empty(), "This asset references no other assets.");
        assert_eq!(Which::UsedBy.empty(), "No opened or loaded asset references this one.");
        assert_eq!(Which::Family.empty(), "No parent template and no derived assets.");
        assert_eq!(MAX_LINKS, 200);
    }
}
