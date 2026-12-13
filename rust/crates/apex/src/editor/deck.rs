//! The control deck, pure: the form's lines (`form::lines`) as the editor draws them. Most lines stay as they are;
//! a run of plain toggles becomes rows of flags, sibling LOD sub-sections become rows of cards, and an open LODs
//! section leads with its falloff curve.
//!
//! A deck line holds indices and titles, never values, so an edit that moves no row leaves the deck equal and the
//! list's scroll where it was. The one line that depends on values, the curve, is a unit: what it plots is read when
//! it is drawn ([`lod_curve`]).

use std::collections::HashMap;

use ap_gdf::PropertyKind;
use titanium::prelude::SectionEdge;

use super::form::{self, Form, Line, PropState, Splice};

/// How many flags a row of the grid holds, and how many cards a row of LODs.
pub const FLAGS_PER_ROW: usize = 3;
pub const CARDS_PER_ROW: usize = 3;

/// One LOD sub-section as a card: its title and the rows it shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LodCard {
    pub title: String,
    pub props: Vec<usize>,
}

/// One line of the deck.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeckLine {
    Section(usize),
    Subgroup(String),
    Prop(usize),
    /// Up to three consecutive plain toggles, side by side.
    Flags(Vec<usize>),
    /// The LODs section's falloff curve, under its heading while the asset has two LODs or more.
    LodCurve,
    /// Up to three sibling LOD sub-sections, side by side.
    LodRow(Vec<LodCard>),
    Vector(Vec<usize>),
    Matrix(usize),
    Buttons(usize),
    Off(usize),
    Notice(usize, usize),
}

/// The deck for `lines`.
pub fn build(form: &Form, states: &[PropState], lines: &[Line]) -> Vec<DeckLine> {
    let mut out = Vec::with_capacity(lines.len());
    let mut k = 0;
    while k < lines.len() {
        match &lines[k] {
            Line::Section(s) => {
                out.push(DeckLine::Section(*s));
                // A folded section is its heading alone.
                let open = lines.get(k + 1).is_some_and(|l| !matches!(l, Line::Section(_)));
                if open && is_lods(form, *s) && lod_curve(form, states).len() >= 2 {
                    out.push(DeckLine::LodCurve);
                }
                k += 1;
            }
            Line::Subgroup(title) if is_lod_title(title) => {
                let (cards, end) = lod_cards(form, lines, k);
                if cards.len() >= 2 {
                    out.extend(cards.chunks(CARDS_PER_ROW).map(|c| DeckLine::LodRow(c.to_vec())));
                    k = end;
                } else {
                    // One LOD alone reads as any sub-section does.
                    out.push(DeckLine::Subgroup(title.clone()));
                    k += 1;
                }
            }
            Line::Prop(p) if plain_toggle(form, *p) => {
                let run: Vec<usize> = lines[k..]
                    .iter()
                    .map_while(|l| match l {
                        Line::Prop(p) if plain_toggle(form, *p) => Some(*p),
                        _ => None,
                    })
                    .collect();
                k += run.len();
                if run.len() >= 2 {
                    out.extend(run.chunks(FLAGS_PER_ROW).map(|c| DeckLine::Flags(c.to_vec())));
                } else {
                    out.push(DeckLine::Prop(*p));
                }
            }
            other => {
                out.push(plain(other));
                k += 1;
            }
        }
    }
    out
}

/// A line the deck draws as the form lists it.
fn plain(line: &Line) -> DeckLine {
    match line {
        Line::Section(s) => DeckLine::Section(*s),
        Line::Subgroup(title) => DeckLine::Subgroup(title.clone()),
        Line::Prop(p) => DeckLine::Prop(*p),
        Line::Vector(parts) => DeckLine::Vector(parts.clone()),
        Line::Matrix(s) => DeckLine::Matrix(*s),
        Line::Buttons(g) => DeckLine::Buttons(*g),
        Line::Off(k) => DeckLine::Off(*k),
        Line::Notice(s, k) => DeckLine::Notice(*s, *k),
    }
}

fn is_lods(form: &Form, s: usize) -> bool {
    form.sections.get(s).is_some_and(|x| x.name.eq_ignore_ascii_case("LODs"))
}

/// A sub-section that is one LOD: "LOD 1" as the deffile titles them, or "Medium LOD" as the mock schema does.
fn is_lod_title(title: &str) -> bool {
    title.starts_with("LOD ") || title.ends_with(" LOD")
}

/// A toggle of the deffile's own: an extension's field, part or table draws its own row.
fn plain_toggle(form: &Form, p: usize) -> bool {
    form.props.get(p).is_some_and(|x| x.def.kind == PropertyKind::Toggle && x.ext.is_none())
}

/// The LOD cards starting at the sub-section title at `k`, and the line after the last of them. A card is a title and
/// the plain rows of that sub-section, ending at the next heading: one holding a vector, a button group or a row of
/// another sub-section is no card, and the run stops before it.
fn lod_cards(form: &Form, lines: &[Line], k: usize) -> (Vec<LodCard>, usize) {
    let mut cards = Vec::new();
    let mut at = k;
    while let Some(Line::Subgroup(title)) = lines.get(at)
        && is_lod_title(title)
    {
        let props: Vec<usize> = lines[at + 1..]
            .iter()
            .map_while(|l| match l {
                Line::Prop(p) if form.props.get(*p).is_some_and(|x| x.ext.is_none() && x.def.subgroup == *title) => {
                    Some(*p)
                }
                _ => None,
            })
            .collect();
        let end = at + 1 + props.len();
        let closed = matches!(lines.get(end), None | Some(Line::Section(_) | Line::Subgroup(_)));
        if props.is_empty() || !closed {
            break;
        }
        cards.push(LodCard { title: title.clone(), props });
        at = end;
    }
    (cards, at)
}

/// The xmodel's LOD slots after the source model, as the linker reads them: the file key, the auto-generate switch,
/// its percent key and the percent xmodel.gdf defaults to.
const LOD_SLOTS: [(&str, &str, &str, f32); 7] = [
    ("mediumLod", "autogenMediumLod", "autogenMediumLodPercent", 50.),
    ("lowLod", "autogenLowLod", "autogenLowLodPercent", 25.),
    ("lowestLod", "autogenLowestLod", "autogenLowestLodPercent", 13.),
    ("lod4File", "autogenLod4", "autogenLod4Percent", 13.),
    ("lod5File", "autogenLod5", "autogenLod5Percent", 13.),
    ("lod6File", "autogenLod6", "autogenLod6Percent", 13.),
    ("lod7File", "autogenLod7", "autogenLod7Percent", 13.),
];

/// What `key` shows for the asset now; `None` for a key the form lacks or the deffile hides.
fn shown_value<'a>(form: &Form, states: &'a [PropState], key: &str) -> Option<&'a str> {
    form.find(key).and_then(|i| states.get(i)).filter(|st| !st.hidden).map(|st| st.value.trim())
}

/// A percent as typed, kept to 0–100; `None` when it is no number.
fn percent_of(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|p| p.is_finite()).map(|p| p.clamp(0., 100.))
}

/// The asset's LODs in order, each with the share of triangles its slot's percent names ("LOD 0" at 100): a slot
/// counts when it has a file or is auto-generated, and the source when it has a file or anything is generated from it.
pub fn lod_curve(form: &Form, states: &[PropState]) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    let mut generated = false;
    for (n, (file, auto, percent, default)) in LOD_SLOTS.iter().enumerate() {
        let auto_on = shown_value(form, states, auto) == Some("1");
        let has_file = shown_value(form, states, file).is_some_and(|v| !v.is_empty());
        generated |= auto_on;
        if auto_on || has_file {
            let share = shown_value(form, states, percent).and_then(percent_of).unwrap_or(*default);
            out.push((format!("LOD {}", n + 1), share));
        }
    }
    if generated || shown_value(form, states, "filename").is_some_and(|v| !v.is_empty()) {
        out.insert(0, ("LOD 0".to_owned(), 100.));
    }
    out
}

/// A share as the deck writes it: whole when it is whole, else to one place.
pub fn percent_text(share: f32) -> String {
    if (share - share.round()).abs() < 0.05 { format!("{share:.0}%") } else { format!("{share:.1}%") }
}

/// The curve's steps in a line: "100% → 50% → 25%".
pub fn curve_summary(points: &[(String, f32)]) -> String {
    points.iter().map(|(_, share)| percent_text(*share)).collect::<Vec<_>>().join(" → ")
}

/// How far the curve stays from the plot's top and bottom edges, so a dot at 100 or 0 is whole.
const CURVE_PAD: f32 = 8.;

/// The falloff as steps in a plot `w` by `h`: every LOD an equal band across, its level held over the band and
/// dropping to the next at the band's end. Returns the polyline and a dot at each band's middle.
pub fn curve_steps(shares: &[f32], w: f32, h: f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    if shares.is_empty() || w <= 0. || h <= 0. {
        return (Vec::new(), Vec::new());
    }
    let band = w / shares.len() as f32;
    let room = (h - 2. * CURVE_PAD).max(0.);
    let mut line = Vec::with_capacity(shares.len() * 2);
    let mut dots = Vec::with_capacity(shares.len());
    for (i, share) in shares.iter().enumerate() {
        let y = CURVE_PAD + (1. - share.clamp(0., 100.) / 100.) * room;
        let (x0, x1) = (band * i as f32, band * (i + 1) as f32);
        line.push([x0, y]);
        line.push([x1, y]);
        dots.push([(x0 + x1) / 2., y]);
    }
    (line, dots)
}

/// What a LOD card says beside its title: the share an auto-generated LOD keeps, or that LOD 0 is the source.
pub fn card_detail(form: &Form, states: &[PropState], card: &LodCard) -> String {
    let find = |kind: PropertyKind, is: &dyn Fn(&str) -> bool| {
        card.props.iter().copied().find(|&p| {
            form.props.get(p).is_some_and(|x| x.def.kind == kind && is(&x.def.key.to_ascii_lowercase()))
        })
    };
    let auto = find(PropertyKind::Toggle, &|k: &str| k.starts_with("autogen"));
    if auto.and_then(|p| states.get(p)).is_some_and(|st| st.value == "1") {
        let share = find(PropertyKind::Number, &|k: &str| k.ends_with("percent"))
            .and_then(|p| states.get(p))
            .and_then(|st| percent_of(&st.value));
        return share.map(|s| format!("{} tris", percent_text(s))).unwrap_or_default();
    }
    if card.title == "LOD 0" { "Source · 100%".to_owned() } else { String::new() }
}

/// The deck line showing property `prop`: its own row, its flags', its card's, its vector's or its section's matrix.
pub fn line_of(deck: &[DeckLine], form: &Form, prop: usize) -> Option<usize> {
    let section = form.props.get(prop)?.section;
    deck.iter().position(|l| match l {
        DeckLine::Prop(p) => *p == prop,
        DeckLine::Flags(props) | DeckLine::Vector(props) => props.contains(&prop),
        DeckLine::LodRow(cards) => cards.iter().any(|c| c.props.contains(&prop)),
        DeckLine::Matrix(s) => {
            *s == section
                && form.sections.get(*s).and_then(|x| x.grid.as_ref()).is_some_and(|g| {
                    super::grid_holds(g, &form.props[prop].def.key)
                })
        }
        _ => false,
    })
}

/// The section whose heading is at or above deck line `top`, else the first: as `form::current_section`, over the
/// deck.
pub fn current_section(deck: &[DeckLine], top: usize) -> Option<usize> {
    let section = |l: &DeckLine| if let DeckLine::Section(s) = l { Some(*s) } else { None };
    deck.iter().take(top.saturating_add(1)).rev().find_map(section).or_else(|| deck.iter().find_map(section))
}

/// Where deck line `i` sits in its section's box (`SectionSlice`): a box is a heading and the lines under it up to
/// the next heading or extension off line, an off line is a box of its own, and lines with no heading above them make
/// a box of their own too. Returns the edge, whether the line opens the form (the first box's head), and whether it is
/// the first line under its box's head.
pub fn slice_edge(deck: &[DeckLine], i: usize) -> (SectionEdge, bool, bool) {
    let opens = |l: &DeckLine| matches!(l, DeckLine::Section(_) | DeckLine::Off(_));
    let Some(line) = deck.get(i) else { return (SectionEdge::Solo, false, false) };
    let start = if matches!(line, DeckLine::Off(_)) {
        i
    } else {
        // Back to the heading that opens this box, or to the line after an off line, or to the top.
        let mut j = i;
        while j > 0 && !matches!(deck[j], DeckLine::Section(_)) && !matches!(deck[j - 1], DeckLine::Off(_)) {
            j -= 1;
        }
        j
    };
    let end = if matches!(line, DeckLine::Off(_)) {
        i + 1
    } else {
        deck[i + 1..].iter().position(opens).map_or(deck.len(), |n| i + 1 + n)
    };
    let edge = match (i == start, i + 1 == end) {
        (true, true) => SectionEdge::Solo,
        (true, false) => SectionEdge::Head,
        (false, true) => SectionEdge::Tail,
        (false, false) => SectionEdge::Body,
    };
    (edge, i == 0, i == start + 1)
}

/// The first property a deck line shows (a matrix, a heading and a button group show none).
fn first_prop(line: &DeckLine) -> Option<usize> {
    match line {
        DeckLine::Prop(p) => Some(*p),
        DeckLine::Flags(props) | DeckLine::Vector(props) => props.first().copied(),
        DeckLine::LodRow(cards) => cards.first().and_then(|c| c.props.first()).copied(),
        _ => None,
    }
}

/// The property a rail pick lands on: the first under section `s`'s heading. `None` when the heading has no row under
/// it (folded, a matrix, a button group) or isn't shown.
pub fn first_row_of(deck: &[DeckLine], s: usize) -> Option<usize> {
    let at = deck.iter().position(|l| *l == DeckLine::Section(s))?;
    deck[at + 1..].iter().take_while(|l| !matches!(l, DeckLine::Section(_))).find_map(first_prop)
}

/// The first row an editor can take the keyboard in, for ↓ from the filter: a row, a vector's first box, or a LOD
/// card's first row (a flag is a switch, not a field).
pub fn first_field(deck: &[DeckLine]) -> Option<usize> {
    deck.iter().find_map(|l| match l {
        DeckLine::Flags(_) => None,
        other => first_prop(other),
    })
}

/// How the list gets from `before` to `after` (AP-EDT-32): `form::splice_plan`'s runs, each distinct deck line
/// standing as one line of its own.
pub fn splice_plan<'a>(before: &'a [DeckLine], after: &'a [DeckLine]) -> Splice {
    if before == after {
        return Splice::Same;
    }
    let mut ids: HashMap<&'a DeckLine, usize> = HashMap::new();
    let mut stand_in = |l: &'a DeckLine| {
        let next = ids.len();
        Line::Prop(*ids.entry(l).or_insert(next))
    };
    let before: Vec<Line> = before.iter().map(&mut stand_in).collect();
    let after: Vec<Line> = after.iter().map(&mut stand_in).collect();
    form::splice_plan(&before, &after)
}

/// Where `prop` sits in its line, for [`walk_target`]: which box of a vector, or which row of a row of cards
/// (counted across the cards). 0 anywhere else.
pub fn component_of(line: &DeckLine, prop: usize) -> usize {
    match line {
        DeckLine::Vector(parts) => parts.iter().position(|&p| p == prop).unwrap_or(0),
        DeckLine::LodRow(cards) => cards.iter().flat_map(|c| &c.props).position(|&p| p == prop).unwrap_or(0),
        _ => 0,
    }
}

/// The card and the row in it that `component` counts to.
fn card_place(cards: &[LodCard], component: usize) -> (usize, usize) {
    let mut left = component;
    for (c, card) in cards.iter().enumerate() {
        if left < card.props.len() {
            return (c, left);
        }
        left -= card.props.len();
    }
    (cards.len().saturating_sub(1), cards.last().map_or(0, |c| c.props.len().saturating_sub(1)))
}

/// ↓ or ↑ from deck line `from` to the next row to put the keyboard in (`form::walk_target`, over the deck): the next
/// property line, the same box of the next vector, or a LOD card's rows. Inside a row of cards the arrow walks the
/// card it is in, top to bottom, then leaves the row; coming into one it takes the same card as it left, else the
/// first. A row of flags is passed over: a switch doesn't take the arrows. `skip` refuses a property (a record
/// table). Returns the line and the property.
pub fn walk_target(
    deck: &[DeckLine],
    from: usize,
    component: usize,
    down: bool,
    skip: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let mut card = 0;
    let mut part = component;
    if let Some(DeckLine::LodRow(cards)) = deck.get(from) {
        let (c, at) = card_place(cards, component);
        (card, part) = (c, 0);
        if let Some(props) = cards.get(c).map(|x| x.props.as_slice()) {
            let next = if down {
                props.iter().skip(at + 1).find(|&&p| !skip(p))
            } else {
                props.iter().take(at).rev().find(|&&p| !skip(p))
            };
            if let Some(&p) = next {
                return Some((from, p));
            }
        }
    }
    let mut k = from;
    loop {
        k = if down { k + 1 } else { k.wrapping_sub(1) };
        let target = match deck.get(k)? {
            DeckLine::Prop(p) => Some(*p).filter(|&p| !skip(p)),
            DeckLine::Vector(parts) => parts.get(part).or(parts.last()).copied().filter(|&p| !skip(p)),
            DeckLine::LodRow(cards) => cards.get(card).or(cards.last()).and_then(|c| {
                let mut rows = c.props.iter().copied().filter(|&p| !skip(p));
                if down { rows.next() } else { rows.next_back() }
            }),
            _ => None,
        };
        if let Some(p) = target {
            return Some((k, p));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ap_gdf::{AssetSchema, PropertyDef};
    use ap_model::record::Values;

    use super::super::form::{Filter, View};
    use super::*;

    fn def(key: &str, category: &str, subgroup: &str, kind: PropertyKind) -> PropertyDef {
        let mut d = PropertyDef::new(key, &form::prettify(key), category, kind, "");
        d.subgroup = subgroup.to_owned();
        d
    }

    /// A model with a source, four flags and a number, and `lods` LOD sub-sections of four rows each.
    fn model(lods: usize) -> Form {
        use PropertyKind::{Number, Text, Toggle};
        let mut props = vec![
            def("filename", "Source", "", Text),
            def("a", "General", "", Toggle),
            def("b", "General", "", Toggle),
            def("c", "General", "", Toggle),
            def("d", "General", "", Toggle),
            def("scale", "General", "", Number),
            def("alone", "General", "", Toggle),
        ];
        for (n, (file, auto, percent, _)) in LOD_SLOTS.iter().take(lods).enumerate() {
            let sub = format!("LOD {}", n + 1);
            props.push(def(auto, "LODs", &sub, Toggle));
            props.push(def(percent, "LODs", &sub, Number));
            props.push(def(file, "LODs", &sub, Text));
            props.push(def(&format!("rigid{n}"), "LODs", &sub, Toggle));
        }
        props.push(def("dropLOD", "LODs", "Distance", Text));
        Form::build(Some(&AssetSchema::new("xmodel", "xmodel.gdf", props)), &Values::new())
    }

    fn states(form: &Form, values: &[(&str, &str)]) -> Vec<PropState> {
        let mut out = vec![PropState::default(); form.props.len()];
        for (key, value) in values {
            if let Some(i) = form.find(key) {
                out[i].value = (*value).to_owned();
            }
        }
        out
    }

    fn deck_of(form: &Form, states: &[PropState], folded: &[usize]) -> Vec<DeckLine> {
        let none = HashSet::new();
        let folded: HashSet<usize> = folded.iter().copied().collect();
        let filter = Filter {
            view: View::All,
            query: "",
            revealed: &none,
            sticky: &none,
            as_list: &none,
            buttons: &[],
            folded: &folded,
            surface: false,
        };
        build(form, states, &form::lines(form, states, &|_| None, &filter))
    }

    fn card(title: &str, props: &[usize]) -> LodCard {
        LodCard { title: title.to_owned(), props: props.to_vec() }
    }

    #[test]
    fn a_run_of_plain_toggles_is_rows_of_three_flags_and_one_alone_stays_a_row() {
        let form = model(0);
        let deck = deck_of(&form, &states(&form, &[]), &[]);
        assert_eq!(
            deck,
            [
                DeckLine::Section(0),
                DeckLine::Prop(0),
                DeckLine::Section(1),
                DeckLine::Flags(vec![1, 2, 3]),
                DeckLine::Flags(vec![4]),
                DeckLine::Prop(5),
                DeckLine::Prop(6),
                DeckLine::Section(2),
                DeckLine::Subgroup("Distance".into()),
                DeckLine::Prop(7),
            ]
        );
    }

    #[test]
    fn sibling_lods_are_rows_of_three_cards_and_one_lod_alone_is_a_plain_sub_section() {
        let form = model(4);
        let deck = deck_of(&form, &states(&form, &[]), &[]);
        assert_eq!(
            deck[8..],
            [
                DeckLine::LodRow(vec![
                    card("LOD 1", &[7, 8, 9, 10]),
                    card("LOD 2", &[11, 12, 13, 14]),
                    card("LOD 3", &[15, 16, 17, 18]),
                ]),
                DeckLine::LodRow(vec![card("LOD 4", &[19, 20, 21, 22])]),
                DeckLine::Subgroup("Distance".into()),
                DeckLine::Prop(23),
            ]
        );
        let one = model(1);
        let deck = deck_of(&one, &states(&one, &[]), &[]);
        assert_eq!(
            deck[8..],
            [
                DeckLine::Subgroup("LOD 1".into()),
                DeckLine::Prop(7),
                DeckLine::Prop(8),
                DeckLine::Prop(9),
                DeckLine::Prop(10),
                DeckLine::Subgroup("Distance".into()),
                DeckLine::Prop(11),
            ]
        );
        assert!(is_lod_title("Medium LOD") && is_lod_title("LOD 4 LOD") && !is_lod_title("Distance"));
    }

    #[test]
    fn a_lod_sub_section_holding_more_than_plain_rows_is_no_card() {
        let form = model(2);
        let lines = vec![
            Line::Section(2),
            Line::Subgroup("LOD 1".into()),
            Line::Prop(7),
            Line::Subgroup("LOD 2".into()),
            Line::Prop(11),
            Line::Buttons(0),
        ];
        let deck = build(&form, &states(&form, &[]), &lines);
        assert_eq!(
            deck,
            [
                DeckLine::Section(2),
                DeckLine::Subgroup("LOD 1".into()),
                DeckLine::Prop(7),
                DeckLine::Subgroup("LOD 2".into()),
                DeckLine::Prop(11),
                DeckLine::Buttons(0),
            ]
        );
    }

    #[test]
    fn the_curve_lists_the_source_and_every_lod_with_a_file_or_generated() {
        let form = model(4);
        assert!(lod_curve(&form, &states(&form, &[])).is_empty());
        let source_only = states(&form, &[("filename", "a.xmodel_bin")]);
        assert_eq!(lod_curve(&form, &source_only), [("LOD 0".to_owned(), 100.)]);
        let set = states(
            &form,
            &[
                ("filename", "a.xmodel_bin"),
                ("autogenMediumLod", "1"),
                ("autogenMediumLodPercent", "60"),
                ("lowLod", "a_low.xmodel_bin"),
                ("autogenLowestLodPercent", "5"),
                ("autogenLod4", "1"),
                ("autogenLod4Percent", "x"),
            ],
        );
        let curve = lod_curve(&form, &set);
        assert_eq!(
            curve,
            [
                ("LOD 0".to_owned(), 100.),
                ("LOD 1".to_owned(), 60.),
                ("LOD 2".to_owned(), 25.),
                ("LOD 4".to_owned(), 13.),
            ]
        );
        assert_eq!(curve_summary(&curve), "100% → 60% → 25% → 13%");
        assert_eq!(percent_text(12.5), "12.5%");
        // A row the deffile hides counts for nothing; a generated LOD with no source file still has a source.
        let mut hidden = set.clone();
        hidden[form.find("autogenMediumLod").unwrap_or_default()].hidden = true;
        assert_eq!(lod_curve(&form, &hidden).len(), 3);
        let generated = states(&form, &[("autogenLowLod", "1")]);
        assert_eq!(lod_curve(&form, &generated), [("LOD 0".to_owned(), 100.), ("LOD 2".to_owned(), 25.)]);
    }

    #[test]
    fn the_curve_leads_an_open_lods_section_with_two_lods_and_scrubbing_a_percent_leaves_the_deck_equal() {
        let form = model(2);
        let none = deck_of(&form, &states(&form, &[("filename", "a")]), &[]);
        assert!(!none.contains(&DeckLine::LodCurve), "one LOD has no falloff");
        let set = states(&form, &[("filename", "a"), ("autogenMediumLod", "1")]);
        let deck = deck_of(&form, &set, &[]);
        assert_eq!(deck[7..9], [DeckLine::Section(2), DeckLine::LodCurve]);
        assert!(!deck_of(&form, &set, &[2]).contains(&DeckLine::LodCurve), "a folded section is its heading alone");
        let scrubbed = states(&form, &[("filename", "a"), ("autogenMediumLod", "1"), ("autogenMediumLodPercent", "31")]);
        assert_eq!(splice_plan(&deck, &deck_of(&form, &scrubbed, &[])), Splice::Same);
        assert_eq!(splice_plan(&none, &deck), Splice::Runs(vec![(8, 8, 1)]), "the curve comes in as one line");
    }

    #[test]
    fn the_curve_is_steps_across_equal_bands_with_a_dot_mid_band() {
        let (line, dots) = curve_steps(&[100., 50.], 200., 68.);
        assert_eq!(line, [[0., 8.], [100., 8.], [100., 34.], [200., 34.]]);
        assert_eq!(dots, [[50., 8.], [150., 34.]]);
        assert_eq!(curve_steps(&[], 200., 68.), (Vec::new(), Vec::new()));
        assert_eq!(curve_steps(&[100.], 0., 68.), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_generated_lods_card_says_its_share_and_lod_0_that_it_is_the_source() {
        let form = model(2);
        let first = card("LOD 1", &[7, 8, 9, 10]);
        assert_eq!(card_detail(&form, &states(&form, &[]), &first), "");
        let on = states(&form, &[("autogenMediumLod", "1"), ("autogenMediumLodPercent", "40")]);
        assert_eq!(card_detail(&form, &on, &first), "40% tris");
        assert_eq!(card_detail(&form, &on, &card("LOD 0", &[0])), "Source · 100%");
    }

    #[test]
    fn a_property_is_found_in_its_row_its_flags_its_card_or_its_vector() {
        let form = model(2);
        let deck = deck_of(&form, &states(&form, &[]), &[]);
        assert_eq!(line_of(&deck, &form, 0), Some(1));
        assert_eq!(line_of(&deck, &form, 3), Some(3), "a flag");
        assert_eq!(line_of(&deck, &form, 4), Some(4));
        assert_eq!(line_of(&deck, &form, 12), Some(8), "a row of the second card");
        assert_eq!(line_of(&deck, &form, 99), None);
        assert_eq!(line_of(&[DeckLine::Vector(vec![5, 6])], &form, 6), Some(0));
        assert_eq!(line_of(&deck_of(&form, &states(&form, &[]), &[2]), &form, 12), None, "folded away");
    }

    #[test]
    fn ap_edt_23_the_rail_marks_the_section_in_view_and_a_pick_lands_on_its_first_row() {
        let deck = vec![
            DeckLine::Off(0),
            DeckLine::Section(0),
            DeckLine::Flags(vec![1, 2]),
            DeckLine::Section(1),
            DeckLine::LodCurve,
            DeckLine::LodRow(vec![card("LOD 1", &[7, 8]), card("LOD 2", &[9])]),
            DeckLine::Section(2),
            DeckLine::Section(3),
            DeckLine::Subgroup("Sub".into()),
            DeckLine::Vector(vec![4, 5, 6]),
        ];
        assert_eq!(current_section(&deck, 0), Some(0), "lines above the first heading: the first section");
        assert_eq!(current_section(&deck, 2), Some(0));
        assert_eq!(current_section(&deck, 5), Some(1));
        assert_eq!(current_section(&deck, usize::MAX), Some(3));
        assert_eq!(current_section(&[], 0), None);
        assert_eq!(first_row_of(&deck, 0), Some(1), "a row of flags: its first");
        assert_eq!(first_row_of(&deck, 1), Some(7), "past the curve, the first card's first row");
        assert_eq!(first_row_of(&deck, 2), None, "a heading with nothing under it");
        assert_eq!(first_row_of(&deck, 3), Some(4), "a vector's first part stands for its row");
        assert_eq!(first_row_of(&deck, 4), None, "a section not shown");
        assert_eq!(first_field(&deck), Some(7), "a switch is no field");
    }

    #[test]
    fn a_section_is_one_box_head_body_tail_and_a_folded_one_or_an_off_line_a_box_alone() {
        use SectionEdge::{Body, Head, Solo, Tail};
        let deck = vec![
            DeckLine::Off(0),
            DeckLine::Section(0),
            DeckLine::Prop(0),
            DeckLine::Flags(vec![1, 2]),
            DeckLine::Prop(3),
            DeckLine::Section(1),
            DeckLine::Prop(4),
            DeckLine::Section(2),
            DeckLine::Section(3),
        ];
        let edges: Vec<_> = (0..deck.len()).map(|i| slice_edge(&deck, i)).collect();
        assert_eq!(
            edges,
            [
                (Solo, true, false),
                (Head, false, false),
                (Body, false, true),
                (Body, false, false),
                (Tail, false, false),
                (Head, false, false),
                (Tail, false, true),
                (Solo, false, false),
                (Solo, false, false),
            ]
        );
        assert_eq!(slice_edge(&deck, 99), (Solo, false, false), "past the end");
    }

    #[test]
    fn lines_with_no_heading_above_them_make_a_box_of_their_own() {
        use SectionEdge::{Body, Head, Solo, Tail};
        let flat = vec![DeckLine::Prop(0), DeckLine::Prop(1), DeckLine::Prop(2)];
        let edges: Vec<_> = (0..3).map(|i| slice_edge(&flat, i).0).collect();
        assert_eq!(edges, [Head, Body, Tail]);
        assert_eq!(slice_edge(&flat, 0), (Head, true, false));
        assert_eq!(slice_edge(&flat, 1), (Body, false, true));
        assert_eq!(slice_edge(&[DeckLine::Prop(0)], 0), (Solo, true, false));
        // After an off line, the lines up to the next heading are a box.
        let after_off = vec![DeckLine::Off(0), DeckLine::Prop(0), DeckLine::Prop(1), DeckLine::Section(0)];
        let edges: Vec<_> = (0..4).map(|i| slice_edge(&after_off, i).0).collect();
        assert_eq!(edges, [Solo, Head, Tail, Solo]);
        assert!(slice_edge(&after_off, 2).2, "the first line under the box's head");
    }

    #[test]
    fn ap_edt_32_only_the_runs_that_differ_are_spliced() {
        let before = vec![DeckLine::Section(0), DeckLine::Flags(vec![1, 2, 3]), DeckLine::Prop(4), DeckLine::Section(1)];
        assert_eq!(splice_plan(&before, &before.clone()), Splice::Same);
        let after = vec![DeckLine::Section(0), DeckLine::Flags(vec![1, 2]), DeckLine::Prop(4), DeckLine::Section(1)];
        assert_eq!(splice_plan(&before, &after), Splice::Runs(vec![(1, 2, 1)]));
        let folded = vec![DeckLine::Section(0), DeckLine::Section(1)];
        assert_eq!(splice_plan(&before, &folded), Splice::Runs(vec![(1, 3, 0)]));
    }

    #[test]
    fn ap_edt_24_the_arrows_walk_rows_vectors_and_down_a_card_and_pass_over_flags() {
        let deck = vec![
            DeckLine::Section(0),
            DeckLine::Prop(0),
            DeckLine::Flags(vec![1, 2]),
            DeckLine::Vector(vec![3, 4, 5]),
            DeckLine::LodRow(vec![card("LOD 1", &[6, 7]), card("LOD 2", &[8, 9])]),
            DeckLine::LodRow(vec![card("LOD 3", &[10])]),
            DeckLine::Vector(vec![11, 12]),
        ];
        let none = |_: usize| false;
        assert_eq!(walk_target(&deck, 1, 0, true, &none), Some((3, 3)), "past the flags");
        assert_eq!(walk_target(&deck, 3, 1, false, &none), Some((1, 0)));
        assert_eq!(walk_target(&deck, 3, 1, true, &none), Some((4, 6)), "into the first card");
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 6), true, &none), Some((4, 7)), "down the card");
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 7), true, &none), Some((5, 10)), "then out of it");
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 8), true, &none), Some((4, 9)));
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 9), false, &none), Some((4, 8)));
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 8), false, &none), Some((3, 3)), "up out of the row");
        assert_eq!(walk_target(&deck, 4, component_of(&deck[4], 9), true, &none), Some((5, 10)), "no second card below");
        assert_eq!(walk_target(&deck, 5, 0, false, &none), Some((4, 7)), "up into a card: its last row");
        assert_eq!(walk_target(&deck, 5, 0, true, &none), Some((6, 11)));
        assert_eq!(walk_target(&deck, 6, 1, true, &none), None, "the end");
        assert_eq!(walk_target(&deck, 1, 0, false, &none), None, "the top");
        let skip_seven = |p: usize| p == 7;
        assert_eq!(walk_target(&deck, 4, 0, true, &skip_seven), Some((5, 10)), "a refused row is passed over");
        assert_eq!(component_of(&deck[3], 5), 2);
        assert_eq!(component_of(&deck[4], 9), 3);
        assert_eq!(component_of(&deck[1], 0), 0);
    }
}
