//! Range pairs, pure: a vector of two numbers whose keys end in `Min` and `Max` (a material's `glossRangeMin` and
//! `glossRangeMax`). The deffile's vector names its parts X and Y; the form names them Minimum and Maximum, respects their step, and won't write a minimum above the maximum (or a maximum below the minimum): a typed value that would
//! invert the range is refused with the reason, and a step stops where the two meet.

use std::cmp::Ordering;

use ap_gdf::{PropertyDef, PropertyKind};

use super::form::Form;
use super::number;

/// Which end of a range a number is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Min,
    Max,
}

impl Bound {
    /// The part's name in the form.
    pub fn label(self) -> &'static str {
        match self {
            Bound::Min => "Minimum",
            Bound::Max => "Maximum",
        }
    }

    fn other(self) -> Bound {
        match self {
            Bound::Min => Bound::Max,
            Bound::Max => Bound::Min,
        }
    }
}

/// The end of a range `key` names by its suffix (`…Min`, `…Max`, `…Minimum`, `…Maximum`, any case), with the stem
/// before it.
fn split(key: &str) -> Option<(&str, Bound)> {
    let lower = key.to_ascii_lowercase();
    for (suffix, bound) in [("minimum", Bound::Min), ("maximum", Bound::Max), ("min", Bound::Min), ("max", Bound::Max)] {
        if lower.len() > suffix.len() && lower.ends_with(suffix) {
            return Some((&key[..key.len() - suffix.len()], bound));
        }
    }
    None
}

/// The end of a range a vector part is: a number in a vector whose key ends in Min or Max.
pub fn bound_of(def: &PropertyDef) -> Option<Bound> {
    if def.kind != PropertyKind::Number || def.vector_key.is_none() {
        return None;
    }
    split(&def.key).map(|(_, b)| b)
}

/// A vector part's name as the form writes it: Minimum or Maximum for a range's ends, else `None` (the deffile's).
pub fn part_label(def: &PropertyDef) -> Option<&'static str> {
    bound_of(def).map(Bound::label)
}

/// Property `i`'s end of its range and the property at the other end: the two numbers of one vector, in one section,
/// with one stem (`glossRange`) and one `Min` and one `Max`. `None` for anything else.
pub fn pair_of(form: &Form, i: usize) -> Option<(Bound, usize)> {
    let prop = form.props.get(i)?;
    let bound = bound_of(&prop.def)?;
    let (stem, _) = split(&prop.def.key)?;
    let vector = prop.def.vector_key.as_deref()?;
    let parts: Vec<usize> = form.sections.get(prop.section)?
        .props
        .iter()
        .copied()
        .filter(|&p| form.props[p].def.vector_key.as_deref() == Some(vector))
        .collect();
    if parts.len() != 2 {
        return None;
    }
    let other = parts.into_iter().find(|&p| p != i)?;
    let (other_stem, other_bound) = split(&form.props[other].def.key)?;
    (other_bound == bound.other() && other_stem.eq_ignore_ascii_case(stem) && bound_of(&form.props[other].def).is_some())
        .then_some((bound, other))
}

/// `min` and `max` as typed make an inverted range. Values that aren't numbers can't be compared, so they never do.
pub fn inverted(min: &str, max: &str) -> bool {
    match (number::parse(min.trim()), number::parse(max.trim())) {
        (Some(a), Some(b)) => a.cmp(b) == Ordering::Greater,
        _ => false,
    }
}

/// `value` at `bound` with `other` at the other end makes an inverted range.
pub fn would_invert(bound: Bound, value: &str, other: &str) -> bool {
    match bound {
        Bound::Min => inverted(value, other),
        Bound::Max => inverted(other, value),
    }
}

/// Why a typed value isn't written: what it would do and the two ways out.
pub fn refusal(bound: Bound, value: &str, other: &str) -> String {
    match bound {
        Bound::Min => format!(
            "Minimum {value} wasn’t saved: it is above the maximum ({other}). Enter {other} or less, or raise the maximum first."
        ),
        Bound::Max => format!(
            "Maximum {value} wasn’t saved: it is below the minimum ({other}). Enter {other} or more, or lower the minimum first."
        ),
    }
}

/// What a step that stopped at the other end says.
pub fn stopped(bound: Bound, other: &str) -> String {
    match bound {
        Bound::Min => format!("Minimum stops at the maximum ({other}). Raise the maximum to go higher."),
        Bound::Max => format!("Maximum stops at the minimum ({other}). Lower the minimum to go lower."),
    }
}

/// The minimum's problem while the stored range is inverted (a value from the GDT, or written elsewhere). The row
/// writes it after the part's name ("Minimum: Higher than the maximum (0.2)…").
pub fn problem(min: &str, max: &str) -> Option<String> {
    inverted(min, max)
        .then(|| format!("Higher than the maximum ({}), so the range is inverted. Lower it or raise the maximum.", max.trim()))
}

/// What a step of a range's end writes: `next` as it is while the range stays whole; the other end's value when the
/// step would pass it; `None` when the value already sits on the other end (nothing to write).
pub fn step_target(bound: Bound, current: &str, next: String, other: &str) -> Option<String> {
    if !would_invert(bound, &next, other) {
        return Some(next);
    }
    let at_other = matches!((number::parse(current), number::parse(other)), (Some(a), Some(b)) if a.same(b));
    (!at_other).then(|| other.trim().to_owned())
}

/// Preserve authored increments. Use a decimal fallback for continuous ranges without one.
pub fn step(def: &PropertyDef) -> f64 {
    let step = number::step_of(def);
    if def.step > 0. || def.is_integer || step < 1. { step } else { 0.1 }
}

#[cfg(test)]
mod tests {
    use ap_gdf::AssetSchema;
    use ap_model::record::Values;

    use super::*;

    fn part(key: &str, vector: &str, part: &str) -> PropertyDef {
        let mut d = PropertyDef::new(key, &format!("Gloss Range {part}"), "Specular", PropertyKind::Number, "");
        d.vector_key = Some(vector.to_owned());
        d.vector_title = Some("Gloss Range".to_owned());
        d.vector_part = Some(part.to_owned());
        d
    }

    fn form(props: Vec<PropertyDef>) -> Form {
        Form::build(Some(&AssetSchema::new("material", "material.gdf", props)), &Values::new())
    }

    #[test]
    fn a_vectors_min_and_max_parts_are_named_minimum_and_maximum() {
        assert_eq!(part_label(&part("glossRangeMin", "glossRangeMin", "X")), Some("Minimum"));
        assert_eq!(part_label(&part("glossRangeMax", "glossRangeMin", "Y")), Some("Maximum"));
        assert_eq!(part_label(&part("fadeMinimum", "fadeMinimum", "X")), Some("Minimum"));
        assert_eq!(part_label(&part("originX", "originX", "X")), None);
        let mut alone = part("glossRangeMin", "glossRangeMin", "X");
        alone.vector_key = None;
        assert_eq!(part_label(&alone), None, "not a vector's part");
        assert_eq!(part_label(&part("max", "max", "X")), None, "a suffix with no stem");
    }

    #[test]
    fn a_pair_is_one_vectors_min_and_max_with_one_stem() {
        let f = form(vec![part("glossRangeMin", "glossRangeMin", "X"), part("glossRangeMax", "glossRangeMin", "Y")]);
        assert_eq!(pair_of(&f, 0), Some((Bound::Min, 1)));
        assert_eq!(pair_of(&f, 1), Some((Bound::Max, 0)));
        let mixed = form(vec![part("fooMin", "fooMin", "X"), part("barMax", "fooMin", "Y")]);
        assert_eq!(pair_of(&mixed, 0), None, "two stems");
        let three = form(vec![
            part("aMin", "aMin", "X"),
            part("aMax", "aMin", "Y"),
            part("aMid", "aMin", "Z"),
        ]);
        assert_eq!(pair_of(&three, 0), None, "three parts");
        let two_mins = form(vec![part("aMin", "aMin", "X"), part("AMIN", "aMin", "Y")]);
        assert_eq!(pair_of(&two_mins, 0), None);
    }

    #[test]
    fn an_inverted_range_is_refused_with_its_reason_and_a_step_stops_at_the_other_end() {
        assert!(inverted("0.8", "0.2"));
        assert!(!inverted("0.2", "0.2") && !inverted("0.2", "0.8") && !inverted("x", "0"));
        assert!(would_invert(Bound::Min, "2", "1"));
        assert!(would_invert(Bound::Max, "0.5", "1"));
        assert!(!would_invert(Bound::Max, "1.5", "1"));
        assert_eq!(
            refusal(Bound::Min, "2", "1"),
            "Minimum 2 wasn’t saved: it is above the maximum (1). Enter 1 or less, or raise the maximum first."
        );
        assert!(refusal(Bound::Max, "0", "0.5").starts_with("Maximum 0 wasn’t saved: it is below the minimum (0.5)."));
        assert_eq!(step_target(Bound::Min, "0.9", "1.1".into(), "1").as_deref(), Some("1"), "stops at the maximum");
        assert_eq!(step_target(Bound::Min, "1", "1.1".into(), "1"), None, "already there");
        assert_eq!(step_target(Bound::Min, "0.5", "0.6".into(), "1").as_deref(), Some("0.6"));
        assert_eq!(step_target(Bound::Max, "0.6", "0.4".into(), "0.5").as_deref(), Some("0.5"));
        assert_eq!(
            problem("0.8", "0.2").as_deref(),
            Some("Higher than the maximum (0.2), so the range is inverted. Lower it or raise the maximum.")
        );
        assert_eq!(problem("0", "1"), None);
        assert!(stopped(Bound::Max, "0.5").contains("Lower the minimum"));
    }

    #[test]
    fn a_range_respects_authored_steps_and_falls_back_to_decimals() {
        let mut d = part("glossRangeMin", "glossRangeMin", "X");
        d.step = 0.;
        d.min = 0.;
        d.max = 100.;
        assert_eq!(step(&d), 0.1);
        d.step = 1.;
        assert_eq!(step(&d), 1.);
        d.step = 0.01;
        assert_eq!(step(&d), 0.01);
        d.step = 1.;
        d.is_integer = true;
        assert_eq!(step(&d), 1.);
    }
}
