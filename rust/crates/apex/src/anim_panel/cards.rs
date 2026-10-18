//! The xanim properties panel's cards, pure (C# `AssetEditorViewModel.Panel`, AP-ANIM-02 to -05): which sections
//! become cards, what a folded card says, and the panel's own counts.

use crate::editor::form::{Form, Line, PropState};

/// The deffile sections the dock replaces: exported notes and the three kinds of GDT notes (AP-ANIM-02).
pub fn is_notetrack_section(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["exported notetracks", "notetracks", "fx notetracks", "sound notetracks"].iter().any(|p| n.starts_with(p))
}

/// The cards in form order, each with the lines the form lists for it now; a section with nothing to show drops out.
pub fn cards(form: &Form, lines: &[Line]) -> Vec<(usize, Vec<Line>)> {
    let mut out: Vec<(usize, Vec<Line>)> = Vec::new();
    let mut open = false;
    for line in lines {
        match line {
            Line::Section(s) => {
                open = !is_notetrack_section(&form.sections[*s].name);
                if open {
                    out.push((*s, Vec::new()));
                }
            }
            other if open => {
                if let Some(last) = out.last_mut() {
                    last.1.push(other.clone());
                }
            }
            _ => {}
        }
    }
    out
}

/// A value that isn't hidden by a rule and differs from the default.
fn is_set(form: &Form, states: &[PropState], i: usize) -> bool {
    !states[i].hidden && states[i].value != form.props[i].def.default
}

/// What a card's header says about its values (AP-ANIM-03): "all default", "1 set" or "N set".
pub fn summary(form: &Form, states: &[PropState], section: usize) -> String {
    match form.sections[section].props.iter().filter(|&&i| is_set(form, states, i)).count() {
        0 => "all default".into(),
        1 => "1 set".into(),
        n => format!("{n} set"),
    }
}

/// "AssetViewer…" cards start folded unless they hold a set value (AP-ANIM-04).
pub fn starts_folded(form: &Form, states: &[PropState], section: usize) -> bool {
    form.sections[section].name.to_ascii_lowercase().starts_with("assetviewer")
        && !form.sections[section].props.iter().any(|&i| is_set(form, states, i))
}

/// The panel's All / Changed / Problems counts: its own properties, rule-hidden ones left out (AP-ANIM-05).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelCounts {
    pub shown: usize,
    pub changed: usize,
    pub problems: usize,
}

pub fn counts(form: &Form, states: &[PropState]) -> PanelCounts {
    let mut c = PanelCounts::default();
    for section in form.sections.iter().filter(|s| !is_notetrack_section(&s.name)) {
        for &i in &section.props {
            let st = &states[i];
            if st.hidden {
                continue;
            }
            c.shown += 1;
            c.changed += usize::from(st.was.is_some());
            c.problems += usize::from(st.problem.is_some());
        }
    }
    c
}

/// How many rows a folded card would show.
pub fn row_count(lines: &[Line]) -> usize {
    lines
        .iter()
        .map(|l| match l {
            Line::Prop(_) | Line::Matrix(_) => 1,
            Line::Vector(parts) => usize::from(!parts.is_empty()),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
    use ap_model::record::Values;

    use super::*;

    fn def(key: &str, section: &str, default: &str) -> PropertyDef {
        let mut d = PropertyDef::new(key, key, section, PropertyKind::Text, "");
        d.default = default.into();
        d
    }

    fn form() -> Form {
        let schema = AssetSchema::new("xanim", "xanim.gdf", vec![
            def("filename", "Source Files", ""),
            def("type", "Settings", "relative"),
            def("looping", "Settings", "0"),
            def("customnote0action", "Notetracks", "None"),
            def("fx_customnote0action", "FX Notetracks", "None"),
            def("previewModel", "AssetViewer Preview", ""),
        ]);
        Form::build(Some(&schema), &Values::default())
    }

    fn state(value: &str) -> PropState {
        PropState { value: value.into(), ..Default::default() }
    }

    #[test]
    fn ap_anim_02_notetrack_sections_never_become_cards_and_empty_ones_drop() {
        let f = form();
        assert!(is_notetrack_section("SOUND Notetracks 2") && is_notetrack_section("Exported Notetracks"));
        assert!(!is_notetrack_section("Settings"));
        let lines = vec![Line::Section(0), Line::Prop(0), Line::Section(1), Line::Prop(1), Line::Section(2), Line::Prop(3), Line::Section(3), Line::Prop(4)];
        let c = cards(&f, &lines);
        assert_eq!(c.iter().map(|(s, _)| f.sections[*s].name.as_str()).collect::<Vec<_>>(), ["Source Files", "Settings"]);
        assert_eq!(c[1].1, [Line::Prop(1)]);
        assert_eq!(row_count(&c[1].1), 1);
    }

    #[test]
    fn ap_anim_03_a_folded_card_counts_values_that_differ_from_the_default() {
        let f = form();
        let mut states: Vec<PropState> = ["", "relative", "0", "None", "None", ""].iter().map(|v| state(v)).collect();
        let settings = f.sections.iter().position(|s| s.name == "Settings").unwrap();
        assert_eq!(summary(&f, &states, settings), "all default");
        states[2] = state("1");
        assert_eq!(summary(&f, &states, settings), "1 set");
        states[1] = state("delta");
        assert_eq!(summary(&f, &states, settings), "2 set");
        // A value a rule hides doesn't count.
        states[1].hidden = true;
        assert_eq!(summary(&f, &states, settings), "1 set");
    }

    #[test]
    fn ap_anim_04_assetviewer_cards_start_folded_unless_set() {
        let f = form();
        let mut states: Vec<PropState> = ["", "relative", "0", "None", "None", ""].iter().map(|v| state(v)).collect();
        let viewer = f.sections.iter().position(|s| s.name.starts_with("AssetViewer")).unwrap();
        assert!(starts_folded(&f, &states, viewer));
        states[5] = state("viewmodel_x");
        assert!(!starts_folded(&f, &states, viewer));
        assert!(!starts_folded(&f, &states, 1));
    }

    #[test]
    fn ap_anim_05_counts_are_the_panels_own_without_hidden_rows() {
        let f = form();
        let mut states: Vec<PropState> = ["", "relative", "0", "None", "None", ""].iter().map(|v| state(v)).collect();
        states[0].problem = Some("No file".into());
        states[2].was = Some("1".into());
        states[3].was = Some("Sound".into()); // a notetrack row: the dock's, not the panel's
        states[5].hidden = true;
        assert_eq!(counts(&f, &states), PanelCounts { shown: 3, changed: 1, problems: 1 });
    }
}
