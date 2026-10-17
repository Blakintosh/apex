//! The Inspector (AP-EDT-26, -27): what the selected property does and where its value comes from, the asset's
//! problems, and its links: the assets it uses, the ones that use it, and its family.

use ap_gdf::PropertyKind;
use ap_model::lines;
use ap_model::record::RecordId;
use titanium::prelude::*;

use super::form::{self, View};
use super::widgets::{FieldKind, kind_of};
use super::{AssetEditor, EditorEvent};

/// The most links a list draws (C# draws up to 200 a list).
const MAX_LINKS: usize = 200;

pub(super) const USES_EMPTY: &str = "This asset references no other assets.";
pub(super) const USED_BY_EMPTY: &str = "No opened or loaded asset references this one.";
pub(super) const FAMILY_EMPTY: &str = "No parent template and no derived assets.";

/// One change as the "Your changes" list says it: `(old, new)` (AP-EDT-28). A record table says it in rows,
/// anything else in its values with `(empty)` for nothing.
pub(super) fn change_pair(prop: &form::FormProp, was: &str, now: &str) -> (String, String) {
    if prop.ext.is_some_and(|e| e.list) {
        return ap_ext::table::describe(was, now);
    }
    let show = |v: &str| if v.is_empty() { "(empty)".to_owned() } else { v.to_owned() };
    (show(was), show(now))
}

/// One asset the Inspector links to.
#[derive(Clone)]
pub(super) struct Link {
    name: String,
    /// Why it's listed: the property naming it, "Parent", "Derived".
    via: String,
    id: Option<RecordId>,
    /// A shipped asset's Uses row: where it leads (stock/panel.rs).
    stock: Option<crate::stock::panel::UseTarget>,
}

/// The Inspector as a view of its own, drawn from the last frame until what it shows changes, so the form scrolls
/// without laying it out again.
pub(super) struct InspectorView {
    pub(super) editor: WeakEntity<AssetEditor>,
}

impl Render for InspectorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.editor.upgrade() {
            Some(editor) => editor.update(cx, |e, cx| e.inspector_element(cx)),
            None => vstack().into_any_element(),
        }
    }
}

/// The Inspector's three lists, worked out once per store revision (Used by scans every asset Apex has read).
pub(super) struct Links {
    uses: Vec<Link>,
    used_by: Vec<Link>,
    family: Vec<Link>,
}

impl AssetEditor {
    fn links_now(&mut self, cx: &App) -> std::rc::Rc<Links> {
        let revision = self.document.read(cx).store.revision();
        if let Some((at, links)) = &self.links
            && *at == revision
        {
            return links.clone();
        }
        let (uses, used_by, family) = self.links(cx);
        let links = std::rc::Rc::new(Links { uses, used_by, family });
        self.links = Some((revision, links.clone()));
        links
    }

    /// The assets this one names in its references and material lists (Uses), the loaded assets naming it among
    /// those Apex has read (Used by), and its parent chain and the assets derived from it (Family).
    fn links(&self, cx: &App) -> (Vec<Link>, Vec<Link>, Vec<Link>) {
        let store = &self.document.read(cx).store;
        // ── Stock (stock/): a shipped asset's Uses are what the helper's walk found it referencing ──
        if let Some(panel) = &self.stock {
            let uses = panel
                .uses
                .iter()
                .map(|u| Link { name: u.name.clone(), via: format!("{} · {}", u.kind, u.zone), id: None, stock: Some(u.target.clone()) })
                .collect();
            return (uses, Vec::new(), Vec::new());
        }
        let mut uses = Vec::new();
        for (p, st) in self.form.props.iter().zip(&self.states) {
            if st.hidden || st.value.is_empty() {
                continue;
            }
            let names: Vec<(String, &str)> = match kind_of(&p.def) {
                FieldKind::Ref => vec![(st.value.clone(), p.def.ref_type.as_str())],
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
        let rec = store.record(self.id);
        let name = rec.name();
        let mut used_by = Vec::new();
        for (id, other) in store.records() {
            if id == self.id || !other.is_materialized() {
                continue;
            }
            let Some(schema) = store.schema(other.type_name()) else { continue };
            for (k, v) in store.values(id).iter() {
                let refers = schema.find(k).is_some_and(|d| d.kind == PropertyKind::AssetRef)
                    && ap_gdt::edits::eq_ignore_case(v, name);
                if refers {
                    used_by.push(Link { name: other.name().to_owned(), via: k.to_owned(), id: Some(id), stock: None });
                    break;
                }
            }
        }
        let mut family: Vec<Link> = store
            .ancestors(self.id)
            .into_iter()
            .map(|a| Link { name: store.record(a).name().to_owned(), via: "Parent".into(), id: Some(a), stock: None })
            .collect();
        if let Some(missing) = rec.parent().filter(|_| self.header.parent_missing) {
            family.push(Link { name: missing.to_owned(), via: "Parent".into(), id: None, stock: None });
        }
        family.extend(store.derivers_of(name).iter().map(|&d| Link {
            name: store.record(d).name().to_owned(),
            via: "Derived".into(),
            id: Some(d),
            stock: None,
        }));
        (uses, used_by, family)
    }

    fn link_list(&self, title: &str, tip: &str, empty: &str, links: &[Link], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut list = vstack().gap(Space::S0_5).child(
            hstack()
                .gap(Space::S1)
                .child(text(Text::BodyStrong, title.to_owned()).tooltip(tip.to_owned()))
                .child(text(Text::Caption, links.len().to_string()).fg(Fg::Subtle)),
        );
        if links.is_empty() {
            list = list.child(text(Text::Caption, empty.to_owned()).fg(Fg::Subtle));
        }
        // A popular material can be used by hundreds; the first 200 are enough to follow.
        for (k, link) in links.iter().take(MAX_LINKS).enumerate() {
            let mut row = ListRow::new((SharedString::from(format!("link-{title}")), k), link.name.clone())
                .mono()
                .detail(link.via.clone())
                .compact();
            match (link.id, &link.stock) {
                (None, Some(target)) => {
                    let (this, target) = (cx.entity(), target.clone());
                    row = row.on_click(move |_, cx| {
                        this.update(cx, |_, cx| cx.emit(EditorEvent::OpenStock(target.clone())));
                    });
                }
                (Some(id), _) => {
                    let this = cx.entity();
                    row = row.on_click(move |_, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Open(id))));
                }
                (None, None) => row = row.trailing(Badge::new("Missing").intent(Intent::Danger)),
            }
            list = list.child(row);
        }
        if links.len() > MAX_LINKS {
            list = list.child(text(Text::Caption, format!("{} more not shown.", links.len() - MAX_LINKS)).fg(Fg::Subtle));
        }
        if let Some(panel) = self.stock.as_ref().filter(|p| title == "Uses" && links.is_empty() && !p.uses_note.is_empty()) {
            list = list.child(text(Text::Caption, panel.uses_note.clone()).fg(Fg::Subtle));
        }
        list
    }

    fn property_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = self.selected.filter(|&p| p < self.form.props.len()) else {
            return text(Text::Body, "Select a property to see what it does and where its value comes from.")
                .fg(Fg::Subtle)
                .into_any_element();
        };
        let def = &self.form.props[p].def;
        let st = &self.states[p];
        let shown = |v: &str| if v.is_empty() { "(empty)".to_owned() } else { v.to_owned() };
        let value_row = |label: &str, name: Option<&str>, value: String| {
            vstack()
                .child(
                    hstack()
                        .gap(Space::S2)
                        .child(text(Text::Caption, label.to_owned()).fg(Fg::Muted))
                        .children(name.map(|n| text(Text::MonoSmall, n.to_owned()).fg(Fg::Subtle).truncate())),
                )
                .child(text(Text::Mono, value.clone()).truncate().tooltip(value))
        };
        let mut section = vstack()
            .gap(Space::S2)
            .child(text(Text::Subhead, def.label.clone()))
            .child(text(Text::MonoSmall, def.key.clone()).fg(Fg::Muted));
        if !def.description.is_empty() {
            section = section.child(text(Text::Body, def.description.clone()));
        }
        if let Some(problem) = &st.problem {
            section = section.child(text(Text::Body, problem.clone()).intent(Intent::Danger));
        }
        if let Some(range) = form::range_text(def) {
            section = section.child(text(Text::Caption, range).fg(Fg::Muted));
        }
        if !def.extension.is_empty() {
            section = section.child(
                text(
                    Text::Caption,
                    format!("From the {} extension. Saved in {}x, beside the GDT.", def.extension, self.header.gdt),
                )
                .fg(Fg::Muted),
            );
        }
        section = section.child(value_row("This asset", None, shown(&st.value)));
        // The row is there only for an asset with a parent, and names it.
        if let Some(parent) = &self.header.parent {
            section =
                section.child(value_row("Parent", Some(parent), st.parent.as_deref().map_or_else(|| "—".to_owned(), shown)));
        }
        section = section.child(value_row("Default", None, shown(&def.default)));
        if st.overrides() && st.was.is_none() {
            let this = cx.entity();
            section = section.child(
                Button::new("inspector-use-parent", "Use parent value")
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| this.update(cx, |e, cx| e.use_parent(p, window, cx))),
            );
        }
        if let Some(was) = &st.was {
            let this = cx.entity();
            let was = if was.is_empty() { "empty".to_owned() } else { was.clone() };
            section = section.child(
                Button::new("inspector-undo", format!("Undo change (was {was})"))
                    .size(ControlSize::Compact)
                    .icon(Icon::Undo)
                    .on_click(move |_, window, cx| this.update(cx, |e, cx| e.undo_row(p, window, cx))),
            );
        }
        section.into_any_element()
    }

    /// This session's edits on the asset as (label, old, new), in form order (AP-EDT-28).
    pub(super) fn changes_now(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for section in &self.form.sections {
            for &p in &section.props {
                let (Some(prop), Some(st)) = (self.form.props.get(p), self.states.get(p)) else { continue };
                if st.hidden {
                    continue;
                }
                if let Some(was) = &st.was {
                    let (old, new) = change_pair(prop, was, &st.value);
                    out.push((prop.def.label.clone(), old, new));
                }
            }
        }
        out
    }

    fn changes_section(&self) -> Option<AnyElement> {
        let changes = self.changes_now();
        if changes.is_empty() {
            return None;
        }
        let mut list = vstack().gap(Space::S1).child(
            hstack()
                .gap(Space::S1)
                .child(text(Text::BodyStrong, "Your changes"))
                .child(text(Text::Caption, changes.len().to_string()).fg(Fg::Subtle)),
        );
        for (label, old, new) in changes {
            let line = format!("{old} → {new}");
            list = list.child(
                vstack()
                    .child(text(Text::Caption, label).fg(Fg::Muted))
                    .child(text(Text::MonoSmall, line.clone()).truncate().tooltip(line)),
            );
        }
        Some(list.into_any_element())
    }

    /// The Inspector column (Ctrl+Shift+B shows and hides it).
    pub(super) fn inspector_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let problems = self.counts.problems;
        let summary = (problems > 0).then(|| {
            let this = cx.entity();
            hstack()
                .gap(Space::S2)
                .align(Align::Center)
                .child(
                    text(
                        Text::Body,
                        format!("{problems} {} on this asset", if problems == 1 { "problem" } else { "problems" }),
                    )
                    .intent(Intent::Danger),
                )
                .child(
                    Button::new("show-problems", "Show them")
                        .kind(ButtonKind::Link)
                        .size(ControlSize::Compact)
                        .tooltip("List only the properties with problems (the editor's Problems view)")
                        .on_click(move |_, _, cx| this.update(cx, |e, cx| e.set_view(View::Problems, cx))),
                )
        });
        let links = self.links_now(cx);
        let body = vstack()
            .gap(Space::S4)
            .pad(Space::S4)
            .children(summary)
            .child(self.property_section(cx))
            .children(self.changes_section())
            .child(divider())
            .child(self.link_list("Uses", "Assets this one references", USES_EMPTY, &links.uses, cx))
            .child(self.link_list(
                "Used by",
                "Assets that reference this one (among loaded and opened assets)",
                USED_BY_EMPTY,
                &links.used_by,
                cx,
            ))
            .child(self.link_list(
                "Family",
                "Parent templates and assets derived from this one",
                FAMILY_EMPTY,
                &links.family,
                cx,
            ));
        vstack()
            .fill()
            .child(Card::new().grow().child(vstack().grow().scroll("inspector").child(body)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_gdf::PropertyDef;

    fn prop(def: PropertyDef) -> form::FormProp {
        form::FormProp { def, section: 0, extra: false, ext: None }
    }

    #[test]
    fn ap_edt_28_changes_say_old_to_new() {
        let p = prop(PropertyDef::new("k", "K", "G", PropertyKind::Text, ""));
        assert_eq!(change_pair(&p, "50", "60"), ("50".into(), "60".into()));
        assert_eq!(change_pair(&p, "", "60"), ("(empty)".into(), "60".into()));
        assert_eq!(change_pair(&p, "50", ""), ("50".into(), "(empty)".into()));
        let mut table = prop(PropertyDef::new("k", "K", "G", PropertyKind::Text, ""));
        table.ext = Some(form::ExtSlot { schema: 0, list: true });
        assert_eq!(change_pair(&table, "a
b
", "a
b
c
"), ("2 rows".into(), "3 rows".into()));
    }

    #[test]
    fn ap_edt_27_empty_link_sentences() {
        assert_eq!(USES_EMPTY, "This asset references no other assets.");
        assert_eq!(USED_BY_EMPTY, "No opened or loaded asset references this one.");
        assert_eq!(FAMILY_EMPTY, "No parent template and no derived assets.");
        assert_eq!(MAX_LINKS, 200);
    }
}
