use super::*;

use ap_gdf::runtime::PropertyRule;

fn def(key: &str, category: &str, kind: PropertyKind) -> PropertyDef {
    PropertyDef::new(key, &prettify(key), category, kind, "")
}

fn values(pairs: &[(&str, &str)]) -> Values {
    let mut v = Values::new();
    for (k, x) in pairs {
        v.insert(*k, (*x).to_owned());
    }
    v
}

fn no_check(_: &PropertyDef, _: &str, _: Option<&[String]>) -> Option<String> {
    None
}

fn state(form: &Form, own: &Values, rules: &HashMap<&str, PropertyRule>, problems: &[&str]) -> Vec<PropState> {
    form.props
        .iter()
        .map(|p| {
            let rule = rules.get(p.def.key.as_str());
            let o = own.get(&p.def.key).map(String::as_str);
            let inputs = StateInputs { own: o, parent: None, change: None, unowned: &p.def.default, rule };
            let mut st = state_of(p, &inputs, &no_check);
            if problems.contains(&p.def.key.as_str()) {
                st.problem = Some("bad".into());
            }
            st
        })
        .collect()
}

#[test]
fn ap_edt_11_keys_read_as_labels() {
    assert_eq!(prettify("fooBarBaz"), "Foo Bar Baz");
    assert_eq!(prettify("lod4File"), "Lod 4 File");
    assert_eq!(prettify("fire_time"), "Fire time");
    assert_eq!(prettify("ADSZoomFov"), "ADSZoom Fov");
    assert_eq!(prettify(""), "");
}

#[test]
fn ap_edt_10_sections_group_in_first_seen_order_and_other_keys_follow_sorted() {
    let schema = AssetSchema::new(
        "weapon",
        "weapon.gdf",
        vec![
            def("a", "General", PropertyKind::Number),
            def("b", "Ammo", PropertyKind::Number),
            def("c", "General", PropertyKind::Toggle),
        ],
    );
    let own = values(&[("zeta", "1"), ("a", "2"), ("Alpha", "x")]);
    let form = Form::build(Some(&schema), &own);
    let names: Vec<&str> = form.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["General", "Ammo", "Other"]);
    let general: Vec<&str> = form.sections[0].props.iter().map(|&i| form.props[i].def.key.as_str()).collect();
    assert_eq!(general, ["a", "c"]);
    let other: Vec<&str> = form.sections[2].props.iter().map(|&i| form.props[i].def.key.as_str()).collect();
    assert_eq!(other, ["Alpha", "zeta"]);
    assert!(form.props[form.find("ZETA").unwrap()].extra);

    let raw = Form::build(None, &own);
    assert_eq!(raw.sections.len(), 1);
    assert_eq!(raw.sections[0].name, "Properties");
    assert_eq!(raw.props.len(), 3);
}

fn sample() -> (Form, Values) {
    let mut lod = def("lod1", "Model", PropertyKind::Text);
    lod.subgroup = "LOD 1".into();
    let mut lod_dist = def("lod1Dist", "Model", PropertyKind::Number);
    lod_dist.subgroup = "LOD 1".into();
    let mut x = def("offsetX", "Model", PropertyKind::Number);
    x.vector_key = Some("offsetX".into());
    x.vector_part = Some("X".into());
    let mut y = def("offsetY", "Model", PropertyKind::Number);
    y.vector_key = Some("offsetX".into());
    y.vector_part = Some("Y".into());
    let schema = AssetSchema::new(
        "xmodel",
        "xmodel.gdf",
        vec![
            def("damage", "General", PropertyKind::Number),
            def("secret", "General", PropertyKind::Text),
            lod,
            lod_dist,
            x,
            y,
        ],
    );
    let own = values(&[("damage", "50"), ("lod1", "a.xmodel_bin")]);
    (Form::build(Some(&schema), &own), own)
}

fn shown(form: &Form, states: &[PropState], own: &Values, view: View, query: &str) -> Vec<Line> {
    let empty = HashSet::new();
    let filter = Filter { view, query, revealed: &empty, sticky: &empty, as_list: &empty, buttons: &[], folded: &empty, surface: false };
    let own = |i: usize| own.get(&form.props[i].def.key).cloned();
    lines(form, states, &own, &filter)
}

#[test]
fn ap_edt_15_16_subsections_head_their_rows_and_vectors_share_a_row() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let got = shown(&form, &states, &own, View::All, "");
    let x = form.find("offsetX").unwrap();
    let y = form.find("offsetY").unwrap();
    assert_eq!(
        got,
        vec![
            Line::Section(0),
            Line::Prop(form.find("damage").unwrap()),
            Line::Prop(form.find("secret").unwrap()),
            Line::Section(1),
            Line::Subgroup("LOD 1".into()),
            Line::Prop(form.find("lod1").unwrap()),
            Line::Prop(form.find("lod1Dist").unwrap()),
            Line::Vector(vec![x, y]),
        ]
    );
}

#[test]
fn ap_edt_18_hidden_rows_never_show_and_views_filter() {
    let (form, own) = sample();
    let hidden = PropertyRule { visible: false, enabled: true, choices: None, choice_labels: None };
    let rules: HashMap<&str, PropertyRule> = [("secret", hidden)].into_iter().collect();
    let states = state(&form, &own, &rules, &["lod1Dist", "secret"]);
    let damage = form.find("damage").unwrap();
    let lod = form.find("lod1").unwrap();
    // Set: the rows holding a value.
    assert_eq!(
        shown(&form, &states, &own, View::Set, ""),
        vec![Line::Section(0), Line::Prop(damage), Line::Section(1), Line::Subgroup("LOD 1".into()), Line::Prop(lod)]
    );
    // Problems: a hidden row counts none.
    let problems = shown(&form, &states, &own, View::Problems, "");
    assert_eq!(
        problems,
        vec![Line::Section(1), Line::Subgroup("LOD 1".into()), Line::Prop(form.find("lod1Dist").unwrap())]
    );
    assert!(!shown(&form, &states, &own, View::All, "").contains(&Line::Prop(form.find("secret").unwrap())));
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    let c = counts(&states, &own_of);
    assert_eq!((c.all, c.set, c.problems, c.changed, c.overrides), (5, 2, 1, 0, 0));
}

#[test]
fn ap_edt_20_the_filter_matches_label_key_or_value() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let damage = form.find("damage").unwrap();
    assert_eq!(shown(&form, &states, &own, View::All, "dama"), vec![Line::Section(0), Line::Prop(damage)]);
    assert_eq!(shown(&form, &states, &own, View::All, "50"), vec![Line::Section(0), Line::Prop(damage)]);
    assert_eq!(shown(&form, &states, &own, View::All, "xmodel_bin").len(), 3);
    // A vector shows when one of its parts matches, by part name too.
    assert!(matches!(shown(&form, &states, &own, View::All, "offsety").last(), Some(Line::Vector(_))));
    assert!(shown(&form, &states, &own, View::All, "nothing like it").is_empty());
}

#[test]
fn ap_edt_21_an_edited_row_stays_in_a_view_it_no_longer_belongs_to() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let secret = form.find("secret").unwrap();
    let empty = HashSet::new();
    let sticky: HashSet<usize> = [secret].into_iter().collect();
    let filter = Filter { view: View::Set, query: "", revealed: &empty, sticky: &sticky, as_list: &empty, buttons: &[], folded: &empty, surface: false };
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    assert!(lines(&form, &states, &own_of, &filter).contains(&Line::Prop(secret)));
}

#[test]
fn ap_edt_22_empty_texts() {
    assert_eq!(empty_text(View::Changed, "", 0), "Nothing changed on this asset yet in this session.");
    assert_eq!(empty_text(View::Problems, "", 0), "No validation problems on this asset.");
    assert_eq!(empty_text(View::Overrides, "", 0), "This asset overrides nothing: every value comes from its parent.");
    assert_eq!(empty_text(View::Set, "", 0), "Nothing is set on this asset yet. Add a property, or switch to All.");
    assert_eq!(
        empty_text(View::All, "x", 2),
        "No properties match the filter. 2 hidden properties match: this type's deffile hides them for the asset's current values."
    );
    assert_eq!(
        empty_text(View::All, "x", 1),
        "No properties match the filter. 1 hidden property matches: this type's deffile hides it for the asset's current values."
    );
}

#[test]
fn ap_prop_30_add_property_lists_unset_rows_with_where_they_sit() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    let rows = unset_rows(&form, &states, &own_of, &HashSet::new(), "");
    let named: Vec<(&str, &str)> = rows.iter().map(|(i, w)| (form.props[*i].def.key.as_str(), w.as_str())).collect();
    assert_eq!(
        named,
        [("secret", "General"), ("lod1Dist", "Model · LOD 1"), ("offsetX", "Model"), ("offsetY", "Model")]
    );
    assert!(unset_rows(&form, &states, &own_of, &HashSet::new(), "zzz").is_empty());
    assert_eq!(unset_empty_text(""), "Every property already has a value.");
    assert_eq!(unset_empty_text("q"), "No property without a value matches.");
}

#[test]
fn ap_prop_40_overrides_and_inherited() {
    let p = FormProp { def: def("damage", "General", PropertyKind::Number), section: 0, extra: false, ext: None };
    let inputs = StateInputs { own: Some("50"), parent: Some("40"), change: None, unowned: "40", rule: None };
    let st = state_of(&p, &inputs, &no_check);
    assert!(st.overrides() && !st.inherited());
    let inputs = StateInputs { own: None, parent: Some("40"), change: None, unowned: "40", rule: None };
    let st = state_of(&p, &inputs, &no_check);
    assert_eq!(st.value, "40");
    assert!(st.inherited() && !st.overrides() && !st.own);
    let change = KeyChange { key: "damage".into(), was: None, now: Some("1".into()) };
    let inputs = StateInputs { own: Some("1"), parent: None, change: Some(&change), unowned: "10", rule: None };
    assert_eq!(state_of(&p, &inputs, &no_check).was.as_deref(), Some("10"));
}

#[test]
fn ap_prop_49_choice_options_keep_the_current_value() {
    let mut d = def("class", "General", PropertyKind::Choice);
    d.choices = vec!["rifle".into(), "smg".into()];
    let mut st = PropState { value: "SMG".into(), ..PropState::default() };
    let (opts, at) = choice_options(&d, &st);
    assert_eq!(opts, vec![("rifle".to_owned(), "rifle".to_owned()), ("SMG".to_owned(), "SMG".to_owned())]);
    assert_eq!(at, Some(1));
    st.value = "turret".into();
    let (opts, at) = choice_options(&d, &st);
    assert_eq!(opts.len(), 3);
    assert_eq!(at, Some(2));
    st.value = String::new();
    assert_eq!(choice_options(&d, &st).1, None);
}

#[test]
fn ap_undo_06_status_after_undo_and_redo() {
    let one = vec![("Damage".to_owned(), Some("50".to_owned()), "10".to_owned())];
    assert_eq!(history_text(true, &one, "ar"), "Undid Damage: 50");
    let default = vec![("Damage".to_owned(), None, "10".to_owned())];
    assert_eq!(history_text(false, &default, "ar"), "Redid Damage: 10");
    let empty = vec![("Name".to_owned(), Some(String::new()), String::new())];
    assert_eq!(history_text(true, &empty, "ar"), "Undid Name: (empty)");
    let two = vec![one[0].clone(), default[0].clone()];
    assert_eq!(history_text(true, &two, "ar_x"), "Undid 2 values on ar_x");
}

#[test]
fn ap_undo_07_undo_all_status() {
    assert_eq!(undo_all_text(1, "ar"), "Undid 1 change to ar. Ctrl+Z brings them back.");
    assert_eq!(undo_all_text(3, "ar_x"), "Undid 3 changes to ar_x. Ctrl+Z brings them back.");
}

fn grid_form() -> (Form, Values) {
    let mut defs = Vec::new();
    for row in ["Zombie", "Dog", "Boss", "Robot"] {
        for column in ["Head", "Torso", "Arm", "Leg"] {
            let key = format!("{}{column}", row.to_lowercase());
            defs.push(PropertyDef::new(&key, &format!("{row} {column}"), "Damage", PropertyKind::Number, ""));
        }
    }
    defs.push(def("extra", "Damage", PropertyKind::Number));
    let schema = AssetSchema::new("aitype", "aitype.gdf", defs);
    let own = values(&[("zombieHead", "4")]);
    (Form::build(Some(&schema), &own), own)
}

#[test]
fn ap_mtx_03_the_matrix_shows_in_all_and_set_with_no_filter_and_other_keys_stay_rows() {
    let (form, own) = grid_form();
    assert!(form.sections[0].grid.is_some(), "four rows by four columns is a grid");
    let states = state(&form, &own, &HashMap::new(), &[]);
    let extra = form.find("extra").unwrap();
    assert_eq!(shown(&form, &states, &own, View::All, ""), vec![Line::Section(0), Line::Matrix(0), Line::Prop(extra)]);
    // A filter or another view lists the keys as rows.
    let filtered = shown(&form, &states, &own, View::All, "zombie head");
    assert_eq!(filtered, vec![Line::Section(0), Line::Prop(form.find("zombieHead").unwrap())]);
    assert!(!shown(&form, &states, &own, View::Problems, "").contains(&Line::Matrix(0)));
}

#[test]
fn ap_mtx_04_a_section_shown_as_a_list_lists_its_keys() {
    let (form, own) = grid_form();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let empty = HashSet::new();
    let as_list: HashSet<usize> = [0].into_iter().collect();
    let filter = Filter { view: View::All, query: "", revealed: &empty, sticky: &empty, as_list: &as_list, buttons: &[], folded: &empty, surface: false };
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    let got = lines(&form, &states, &own_of, &filter);
    assert_eq!(got.len(), 1 + 17);
    assert!(!got.contains(&Line::Matrix(0)));
}

#[test]
fn ap_mtx_02_an_extra_section_is_never_a_matrix() {
    let mut own = Values::new();
    for row in ["a", "b", "c", "d"] {
        for column in ["x", "y", "z", "w"] {
            own.insert(format!("{row}_{column}"), "1".to_owned());
        }
    }
    let form = Form::build(None, &own);
    assert!(form.sections[0].grid.is_none());
}

#[test]
fn ap_edt_14_button_groups_sit_above_their_property_or_at_the_sections_end() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let (damage, secret) = (form.find("damage").unwrap(), form.find("secret").unwrap());
    let empty = HashSet::new();
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    // Group 0 sits above "secret" in General; group 1 has no property after it, so it ends Model.
    let places = [(0, Some(secret)), (1, None)];
    let filter = |view, query| Filter { view, query, revealed: &empty, sticky: &empty, as_list: &empty, buttons: &places, folded: &empty, surface: false };
    let got = lines(&form, &states, &own_of, &filter(View::All, ""));
    assert_eq!(&got[..4], [Line::Section(0), Line::Prop(damage), Line::Buttons(0), Line::Prop(secret)]);
    assert_eq!(got.last(), Some(&Line::Buttons(1)));
    // Other views show no buttons; a filter keeps them only beside rows that match.
    assert!(!lines(&form, &states, &own_of, &filter(View::Set, "")).iter().any(|l| matches!(l, Line::Buttons(_))));
    let filtered = lines(&form, &states, &own_of, &filter(View::All, "dama"));
    assert_eq!(filtered, [Line::Section(0), Line::Prop(damage), Line::Buttons(0)]);
}

// ── The rail, the filter, folding, the splice, the keys (AP-EDT-16, -17, -19, -20, -23, -24, -25, -32, -42) ──

/// A section of a grid with `rows` rows of 16 columns: the cap on a section's size decides if it is one.
fn big_grid(rows: usize) -> Form {
    let columns: Vec<String> = ('a'..='p').map(|c| format!("Col{c}")).collect();
    let mut defs = Vec::new();
    for r in 0..rows {
        let row = format!("{}{}", char::from(b'A' + (r / 26) as u8), char::from(b'a' + (r % 26) as u8).to_string().repeat(2));
        for column in &columns {
            let key = format!("{}{column}", row.to_lowercase());
            defs.push(PropertyDef::new(&key, &format!("{row} {column}"), "Big", PropertyKind::Number, ""));
        }
    }
    Form::build(Some(&AssetSchema::new("aitype", "aitype.gdf", defs)), &Values::new())
}

#[test]
fn ap_edt_17_a_section_over_400_rows_is_never_a_matrix() {
    assert_eq!(big_grid(25).sections[0].props.len(), 400);
    assert!(big_grid(25).sections[0].grid.is_some(), "400 rows still make a grid");
    let over = big_grid(26);
    assert_eq!(over.sections[0].props.len(), 416);
    assert!(over.sections[0].grid.is_none(), "416 rows is a list");
}

#[test]
fn ap_edt_17_the_matrix_switch_is_there_in_the_plain_form_only() {
    assert_eq!(matrix_toggle(true, View::All, "", false), Some("Show as list"));
    assert_eq!(matrix_toggle(true, View::Set, "", true), Some("Show as matrix"));
    assert_eq!(matrix_toggle(true, View::Changed, "", false), None);
    assert_eq!(matrix_toggle(true, View::All, "head", false), None);
    assert_eq!(matrix_toggle(false, View::All, "", false), None);
}

fn lines_of(parts: &[&[usize]]) -> Vec<Line> {
    parts.iter().map(|p| if p.len() == 1 { Line::Prop(p[0]) } else { Line::Vector(p.to_vec()) }).collect()
}

#[test]
fn ap_edt_16_down_leaves_a_vector_for_the_same_component_of_the_next() {
    // A heading, prop 0, vector (1 2 3), vector (4 5 6), prop 7.
    let lines = [vec![Line::Section(0)], lines_of(&[&[0], &[1, 2, 3], &[4, 5, 6], &[7]])].concat();
    let none = |_: usize| false;
    // From the vector's Y (component 1): down is the next vector's Y; up is the one before's.
    assert_eq!(walk_target(&lines, 2, 1, true, &none), Some((3, 5)));
    assert_eq!(walk_target(&lines, 3, 1, false, &none), Some((2, 2)));
    // Leaving the last vector for a prop takes the prop; the ends stop.
    assert_eq!(walk_target(&lines, 3, 2, true, &none), Some((4, 7)));
    assert_eq!(walk_target(&lines, 4, 0, true, &none), None);
    assert_eq!(walk_target(&lines, 1, 0, false, &none), None);
    // A shorter vector gives its last component; a refused row (a record table) is passed over.
    let short = [Line::Prop(0), Line::Vector(vec![1, 2]), Line::Prop(3)];
    assert_eq!(walk_target(&short, 0, 2, true, &none), Some((1, 2)));
    assert_eq!(walk_target(&short, 0, 0, true, &|p| p == 1 || p == 2), Some((2, 3)));
}

#[test]
fn ap_edt_19_a_value_cleared_in_set_stays_and_one_that_is_held_does_not_need_to() {
    assert!(keeps_in_set(View::Set, false), "cleared: stays");
    assert!(!keeps_in_set(View::Set, true), "still holding a value: listed by holding it");
    assert!(!keeps_in_set(View::All, false), "only the Set view lists by holding");
    let (form, own) = sample();
    let damage = form.find("damage").unwrap();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let listed = |own: Option<&str>, revealed: bool| passes(&form, damage, &states[damage], own, View::Set, "", revealed);
    assert!(listed(Some("50"), false));
    // Cleared (the key holds an empty value): gone from Set, unless it was kept.
    let mut cleared = states[damage].clone();
    cleared.value = String::new();
    assert!(!cleared.held(Some("")));
    assert!(!passes(&form, damage, &cleared, Some(""), View::Set, "", false));
    assert!(passes(&form, damage, &cleared, Some(""), View::Set, "", true));
}

#[test]
fn ap_edt_20_the_filter_finds_a_choice_by_its_label_and_a_row_by_its_part_and_column_names() {
    let (mut form, own) = sample();
    let mut states = state(&form, &own, &HashMap::new(), &[]);
    let damage = form.find("damage").unwrap();
    let secret = form.find("secret").unwrap();
    // Parts or columns named "Stiffness" are found through the row that holds them.
    form.names.insert(secret, vec!["Stiffness".into(), "spring".into()]);
    assert!(matches_row(&form, secret, &states[secret], "stiff"));
    assert!(matches_row(&form, secret, &states[secret], "spring"));
    assert!(!matches_row(&form, damage, &states[damage], "stiff"));
    // A choice with labels is found by the label of its value.
    form.props[damage].def.kind = PropertyKind::Choice;
    form.props[damage].def.choices = vec!["0".into(), "1".into()];
    form.props[damage].def.choice_labels = Some(vec!["Rifle".into(), "Pistol".into()]);
    states[damage].value = "1".into();
    assert!(matches(&form.props[damage], &states[damage], "pistol"));
    assert!(!matches(&form.props[damage], &states[damage], "rifle"));
}

#[test]
fn ap_edt_20_an_extension_section_the_filter_names_passes_all_its_rows() {
    let (mut form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let (damage, secret) = (form.find("damage").unwrap(), form.find("secret").unwrap());
    // Section 0 ("General") as an extension's: found by its title, its id, or the id as words.
    form.sections[0].search = Some("weapon-tech weapon tech Weapon tech".into());
    form.sections[0].extension = Some("weapon-tech".into());
    assert!(form.sections[0].title_matches("general"));
    assert!(form.sections[0].title_matches("weapon tech"));
    assert!(form.sections[0].title_matches("weapon-tech"));
    assert!(!form.sections[0].title_matches("kick"));
    assert!(!form.sections[0].title_matches(""));
    let none = HashSet::new();
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    let filter = |view| Filter {
        view,
        query: "weapon tech",
        revealed: &none,
        sticky: &none,
        as_list: &none,
        buttons: &[],
        folded: &none,
        surface: false,
    };
    let got = lines(&form, &states, &own_of, &filter(View::All));
    assert_eq!(&got[..3], [Line::Section(0), Line::Prop(damage), Line::Prop(secret)], "every row passes");
    // The view still applies to a named section; and a plain section is not named by its title.
    assert_eq!(lines(&form, &states, &own_of, &filter(View::Set)), [Line::Section(0), Line::Prop(damage)]);
    assert!(form.sections[1].search.is_none() && !form.sections[1].title_matches("model"));
}

#[test]
fn ap_edt_23_the_rail_lists_extensions_first_and_counts_a_buttons_only_section() {
    let (mut form, own) = sample();
    let mut states = state(&form, &own, &HashMap::new(), &[]);
    // Sections: 0 General, 1 Model. Make Model an extension's: it leads the rail.
    form.sections[1].extension = Some("models".into());
    assert_eq!(rail_sections(&form, &states, &[]), [1, 0]);
    // A section whose rows the deffile hides is not listed ... unless a button group sits in it.
    for &i in &form.sections[0].props {
        states[i].hidden = true;
    }
    assert_eq!(rail_sections(&form, &states, &[]), [1]);
    assert_eq!(rail_sections(&form, &states, &[0]), [1, 0]);
}

#[test]
fn ap_edt_23_the_section_in_view_is_the_heading_at_or_above_the_first_row_shown() {
    let lines = vec![Line::Section(2), Line::Prop(0), Line::Prop(1), Line::Section(5), Line::Prop(2)];
    assert_eq!(current_section(&lines, 0), Some(2));
    assert_eq!(current_section(&lines, 2), Some(2));
    assert_eq!(current_section(&lines, 3), Some(5));
    assert_eq!(current_section(&lines, 4), Some(5));
    assert_eq!(current_section(&[], 0), None);
    assert_eq!(current_section(&[Line::Prop(0)], 0), None);
    // Rows above the first heading (an extension's banner): the first section is current.
    assert_eq!(current_section(&[Line::Prop(0), Line::Section(3), Line::Prop(1)], 0), Some(3));
}

#[test]
fn ap_edt_23_a_folded_section_shows_its_heading_only_in_the_plain_form() {
    let (mut form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    form.sections[1].collapsible = true;
    let own_of = |i: usize| own.get(&form.props[i].def.key).cloned();
    let none = HashSet::new();
    let folded: HashSet<usize> = [1].into_iter().collect();
    let filter = |view, query| Filter {
        view,
        query,
        revealed: &none,
        sticky: &none,
        as_list: &none,
        buttons: &[],
        folded: &folded,
        surface: false,
    };
    let plain = lines(&form, &states, &own_of, &filter(View::All, ""));
    assert!(plain.contains(&Line::Section(1)));
    assert!(!plain.iter().any(|l| matches!(l, Line::Subgroup(_) | Line::Vector(_))), "no rows under a folded heading");
    // A filter or another view shows every row it finds.
    assert!(lines(&form, &states, &own_of, &filter(View::All, "lod")).contains(&Line::Subgroup("LOD 1".into())));
    assert!(lines(&form, &states, &own_of, &filter(View::Set, "")).contains(&Line::Prop(form.find("lod1").unwrap())));
    // Its count reads "none set" / "N set".
    assert_eq!(set_count(&form, &states, &own_of, 1), 1);
    assert_eq!(fold_status(0, 0), "all default");
    assert_eq!(fold_status(0, 3), "3 set");
    assert_eq!(fold_status(2, 3), "2 changed");
}

fn run_of(n: usize) -> Vec<Line> {
    (0..n).map(Line::Prop).collect()
}

#[test]
fn ap_edt_32_a_change_splices_the_runs_that_differ_and_keeps_the_rest() {
    let before = run_of(10);
    assert_eq!(splice_plan(&before, &before), Splice::Same);
    // One row leaves: one run of one line removed.
    let mut after = before.clone();
    after.remove(4);
    assert_eq!(splice_plan(&before, &after), Splice::Runs(vec![(4, 5, 0)]));
    // Three runs leave; they are applied last first, so each start is where it was before.
    let after: Vec<Line> = before.iter().filter(|l| !matches!(l, Line::Prop(0 | 5 | 6 | 9))).cloned().collect();
    assert_eq!(splice_plan(&before, &after), Splice::Runs(vec![(9, 10, 0), (5, 7, 0), (0, 1, 0)]));
    // Rows come back: the new lines sit between the ones kept.
    assert_eq!(splice_plan(&after, &before), Splice::Runs(vec![(6, 6, 1), (4, 4, 2), (0, 0, 1)]));
    // Nothing kept in common: one run replaces the lot.
    let other = vec![Line::Prop(20), Line::Prop(21)];
    assert_eq!(splice_plan(&before, &other), Splice::Runs(vec![(0, 10, 2)]));
}

#[test]
fn ap_edt_32_more_than_24_runs_start_the_list_over() {
    let before = run_of(100);
    // Every other row leaves: 50 separate runs.
    let alternate: Vec<Line> = before.iter().step_by(2).cloned().collect();
    assert_eq!(splice_plan(&before, &alternate), Splice::Reset);
    // 24 separate runs still splice, 25 do not.
    let drop = |n: usize| -> Vec<Line> {
        before.iter().enumerate().filter(|(i, _)| !(i % 2 == 1 && *i < n * 2)).map(|(_, l)| l.clone()).collect()
    };
    assert!(matches!(splice_plan(&before, &drop(24)), Splice::Runs(r) if r.len() == 24));
    assert_eq!(splice_plan(&before, &drop(25)), Splice::Reset);
}

#[test]
fn ap_edt_42_the_narrow_pane_rule_is_42_percent_and_96_px() {
    // The kit's row applies it (at most 42 % of the row, at least 96 px), as 0.4.4 does with its scroll padding.
    assert_eq!(titanium::prelude::LabelColumn::NARROW_SHARE, 0.42);
    assert_eq!(titanium::prelude::LabelColumn::NARROW_MIN, 96.);
    let narrow = |fitted: f32, row: f32| fitted.min((row * 0.42).floor().max(96.));
    assert_eq!(narrow(300., 1000.), 300.);
    assert_eq!(narrow(300., 500.), 210.);
    assert_eq!(narrow(180., 200.), 96.);
}

#[test]
fn ap_prop_37_an_extension_row_names_its_extension_and_keys() {
    let mut d = def("wtKick#", "Kick", PropertyKind::Text);
    assert_eq!(extension_note(&d), None);
    d.extension = "weapon-tech".into();
    assert_eq!(
        extension_note(&d).as_deref(),
        Some("From the weapon-tech extension. Saved as wtKick1, wtKick2… in the .gdtx beside the GDT.")
    );
    d.key = "wtEnabled".into();
    assert_eq!(
        extension_note(&d).as_deref(),
        Some("From the weapon-tech extension. Saved as wtEnabled in the .gdtx beside the GDT.")
    );
}

#[test]
fn ap_prop_44_the_range_line_has_no_thousands_separators() {
    let mut d = def("range", "General", PropertyKind::Number);
    assert_eq!(number_range_hint(&d), None);
    d.min = 0.;
    d.max = 12345.5;
    assert_eq!(number_range_hint(&d).as_deref(), Some("Range 0 – 12345.5"));
    d.min = -1234567.;
    assert_eq!(number_range_hint(&d).as_deref(), Some("Range -1234567 – 12345.5"));
}

#[test]
fn ap_prop_73_a_vector_tooltip_lists_every_default() {
    let mut x = def("offsetX", "Model", PropertyKind::Number);
    x.default = "1.5".into();
    let y = def("offsetY", "Model", PropertyKind::Number);
    let mut z = def("offsetZ", "Model", PropertyKind::Number);
    z.default = "0".into();
    assert_eq!(vector_default([&x, &y, &z]), "1.5 (empty) 0");
}

fn material() -> (Form, Values) {
    let schema = AssetSchema::new(
        "material",
        "material.gdf",
        vec![
            def("colorMap", "Maps", PropertyKind::AssetRef),
            def("materialType", "Surface", PropertyKind::Choice),
            def("colorTint", "Surface", PropertyKind::Text),
            def("sort", "Advanced", PropertyKind::Number),
        ],
    );
    let own = values(&[("colorMap", "~wood_c"), ("sort", "3")]);
    (Form::build(Some(&schema), &own), own)
}

fn shown_surface(form: &Form, states: &[PropState], own: &Values, view: View, query: &str, sticky: &HashSet<usize>) -> Vec<Line> {
    let empty = HashSet::new();
    let filter =
        Filter { view, query, revealed: &empty, sticky, as_list: &empty, buttons: &[], folded: &empty, surface: true };
    let own = |i: usize| own.get(&form.props[i].def.key).cloned();
    lines(form, states, &own, &filter)
}

#[test]
fn the_surface_filter_keeps_surface_rows_within_the_view_and_the_query() {
    let (form, own) = material();
    let states = state(&form, &own, &HashMap::new(), &[]);
    let none = HashSet::new();
    assert_eq!(
        shown_surface(&form, &states, &own, View::All, "", &none),
        [Line::Section(0), Line::Prop(0), Line::Section(1), Line::Prop(2)],
        "maps and tint; the material type and the Advanced section go"
    );
    assert_eq!(shown_surface(&form, &states, &own, View::Set, "", &none), [Line::Section(0), Line::Prop(0)]);
    assert_eq!(shown_surface(&form, &states, &own, View::All, "tint", &none), [Line::Section(1), Line::Prop(2)]);
    assert!(shown_surface(&form, &states, &own, View::All, "sort", &none).is_empty(), "the query finds no surface row");
    let sticky: HashSet<usize> = [3].into_iter().collect();
    assert!(
        shown_surface(&form, &states, &own, View::All, "", &sticky).contains(&Line::Prop(3)),
        "a row just edited stays where it is"
    );
}

#[test]
fn a_change_or_a_parent_value_with_nothing_in_it_reads_empty() {
    assert_eq!(shown_value(""), "(empty)");
    assert_eq!(shown_value("  "), "(empty)");
    assert_eq!(shown_value("0.5"), "0.5");
    assert_eq!(undo_entry("Damage", "50"), "Undo change to Damage (was 50)");
    assert_eq!(undo_entry("Color Map", ""), "Undo change to Color Map (was (empty))");
    assert_eq!(parent_entry("Damage", "40"), "Use parent’s Damage (40)");
}

#[test]
fn a_query_with_no_results_in_a_narrow_view_offers_every_property_and_keeps_the_query() {
    assert_eq!(search_all_offer(View::Changed, false, "gloss", 0), Some("No properties match “gloss” in Changed.".to_owned()));
    assert_eq!(
        search_all_offer(View::All, true, "gloss", 0),
        Some("No surface properties match “gloss”.".to_owned())
    );
    assert_eq!(
        search_all_offer(View::Set, true, "gloss", 0),
        Some("No surface properties match “gloss” in Set.".to_owned())
    );
    assert_eq!(search_all_offer(View::All, false, "gloss", 0), None, "All already lists everything");
    assert_eq!(search_all_offer(View::Changed, false, "", 0), None, "no query: the view's own empty text");
    assert_eq!(search_all_offer(View::Changed, false, "gloss", 2), None, "it found something");
}

#[test]
fn a_heading_says_how_many_of_its_rows_the_query_finds_and_what_changed() {
    let (form, own) = sample();
    let states = state(&form, &own, &HashMap::new(), &[]);
    assert_eq!(match_count(&form, &states, 0, "dam"), 1);
    assert_eq!(match_count(&form, &states, 1, "offset"), 2, "both parts of the vector");
    assert_eq!(match_count(&form, &states, 1, ""), 0, "no query, no count");
    assert_eq!(heading_detail(0, 0), "");
    assert_eq!(heading_detail(1, 0), "1 match");
    assert_eq!(heading_detail(3, 2), "3 matches · 2 changed");
    assert_eq!(heading_detail(0, 1), "1 changed");
}
