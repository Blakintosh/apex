//! Number fields' arithmetic (AP-PROP-07, AP-PROP-46..48): stepping in decimal so 0.1 + 0.01 stays exact, typed
//! commits, and the `0.####…` spelling a new value is written in. A value is shown exactly as the GDT spells it; only a
//! value the user changes is printed again, and a change landing on the same number keeps the old spelling.

use ap_gdf::PropertyDef;

/// A decimal number: `mantissa / 10^scale`, exact, like .NET's `decimal` (28 decimal places at most).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dec {
    mantissa: i128,
    scale: u32,
}

/// .NET's `decimal` holds at most 28 decimal places.
const MAX_SCALE: u32 = 28;

impl Dec {
    pub const ZERO: Dec = Dec { mantissa: 0, scale: 0 };

    fn pow10(n: u32) -> i128 {
        10i128.pow(n)
    }

    /// Both at the same scale (the larger), or `None` when that overflows.
    fn aligned(self, other: Dec) -> Option<(i128, i128, u32)> {
        let scale = self.scale.max(other.scale);
        let a = self.mantissa.checked_mul(Self::pow10(scale - self.scale))?;
        let b = other.mantissa.checked_mul(Self::pow10(scale - other.scale))?;
        Some((a, b, scale))
    }

    pub fn add(self, other: Dec) -> Option<Dec> {
        let (a, b, scale) = self.aligned(other)?;
        Some(Dec { mantissa: a.checked_add(b)?, scale }.normalized())
    }

    pub fn mul(self, other: Dec) -> Option<Dec> {
        let d = Dec { mantissa: self.mantissa.checked_mul(other.mantissa)?, scale: self.scale + other.scale };
        Some(d.round_even(MAX_SCALE).normalized())
    }

    pub fn negated(self) -> Dec {
        Dec { mantissa: -self.mantissa, scale: self.scale }
    }

    /// Numeric order (an overflow compares by sign).
    pub fn cmp(self, other: Dec) -> std::cmp::Ordering {
        match self.aligned(other) {
            Some((a, b, _)) => a.cmp(&b),
            None => self.mantissa.signum().cmp(&other.mantissa.signum()),
        }
    }

    pub fn is_zero(self) -> bool {
        self.mantissa == 0
    }

    pub fn abs(self) -> Dec {
        Dec { mantissa: self.mantissa.abs(), scale: self.scale }
    }

    /// Numerically equal (`1.50 == 1.5`).
    pub fn same(self, other: Dec) -> bool {
        self.aligned(other).is_some_and(|(a, b, _)| a == b)
    }

    /// Without trailing zeros in the fraction.
    fn normalized(mut self) -> Dec {
        while self.scale > 0 && self.mantissa % 10 == 0 {
            self.mantissa /= 10;
            self.scale -= 1;
        }
        self
    }

    /// Rounded to `places` decimals, a tie to the even neighbour (.NET `Math.Round(decimal, n)`).
    pub fn round_even(self, places: u32) -> Dec {
        self.round(places, false)
    }

    /// Rounded to `places` decimals, a tie away from zero (`MidpointRounding.AwayFromZero`).
    pub fn round_away(self, places: u32) -> Dec {
        self.round(places, true)
    }

    fn round(self, places: u32, away: bool) -> Dec {
        if self.scale <= places {
            return self;
        }
        let div = Self::pow10(self.scale - places);
        let q = self.mantissa / div;
        let r = (self.mantissa % div).abs();
        let half = div / 2;
        let up = r > half || (r == half && (away || q % 2 != 0));
        let q = if up { q + self.mantissa.signum() } else { q };
        Dec { mantissa: q, scale: places }.normalized()
    }

    /// From a double as .NET's `(decimal)double` would take a short value: its shortest round-trip spelling.
    pub fn from_f64(x: f64) -> Option<Dec> {
        if !x.is_finite() {
            return None;
        }
        parse(&format!("{x}"))
    }

    /// `0.############################`: every digit, no trailing zeros, no exponent; zero is `0`.
    pub fn format(self) -> String {
        let d = self.normalized();
        if d.mantissa == 0 {
            return "0".to_owned();
        }
        let digits = d.mantissa.unsigned_abs().to_string();
        let sign = if d.mantissa < 0 { "-" } else { "" };
        let scale = d.scale as usize;
        if scale == 0 {
            return format!("{sign}{digits}");
        }
        let (int, frac) = if digits.len() > scale {
            (digits[..digits.len() - scale].to_owned(), digits[digits.len() - scale..].to_owned())
        } else {
            ("0".to_owned(), format!("{}{digits}", "0".repeat(scale - digits.len())))
        };
        format!("{sign}{int}.{frac}")
    }
}

/// A number in the invariant culture's grammar (the one parser, `validate::parse_number`'s: white space, a sign,
/// digits with an optional point, an optional exponent; no group separators), exactly.
pub fn parse(text: &str) -> Option<Dec> {
    let t = text.trim_matches(|c: char| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
    let (negative, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (number, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (int, frac) = number.split_once('.').unwrap_or((number, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let exp: i32 = match exponent {
        Some(e) => {
            let digits = e.strip_prefix(['+', '-']).unwrap_or(e);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            e.parse().ok()?
        }
        None => 0,
    };
    let digits = format!("{int}{frac}");
    let digits = digits.trim_start_matches('0');
    // More than 38 significant digits can't be held; a GDT number never has that many.
    if digits.len() > 38 {
        return None;
    }
    let mut mantissa: i128 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    let mut scale = frac.len() as i32 - exp;
    while scale < 0 {
        mantissa = mantissa.checked_mul(10)?;
        scale += 1;
    }
    let mut d = Dec { mantissa: if negative { -mantissa } else { mantissa }, scale: scale as u32 };
    if d.scale > MAX_SCALE {
        d = d.round_even(MAX_SCALE);
    }
    Some(d.normalized())
}

/// `^[+-]?\d{1,3}(,\d{3})+(\.\d+)?$`: a number written with thousands separators.
pub fn is_thousands(text: &str) -> bool {
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, fraction) = match body.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (body, None),
    };
    let mut groups = whole.split(',');
    let first = groups.next().is_some_and(|g| (1..=3).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_digit()));
    let rest: Vec<&str> = groups.collect();
    first
        && !rest.is_empty()
        && rest.iter().all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
        && fraction.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

/// The step a field moves by (AP-PROP-07): the def's step; 1 for integers; a float with no step, 0.1 without a range,
/// else `clamp(10^(floor(log10(max − min)) − 2), 0.001, 1)`. The deffile mapping already filled `def.step` this way,
/// so a non-positive step is the only gap left to cover.
pub fn step_of(def: &PropertyDef) -> f64 {
    if def.step > 0. {
        return def.step;
    }
    if def.is_integer {
        return 1.;
    }
    if def.max > def.min {
        return 10f64.powf((def.max - def.min).log10().floor() - 2.).clamp(0.001, 1.);
    }
    0.1
}

/// `value` moved by `steps` of `step` (AP-PROP-47): the delta is `round(step × steps, 10)` in decimal; an integer
/// field rounds it away from zero and always moves at least `max(1, round(step))`. A value that isn't a number starts
/// from 0 and is overwritten (AP-PROP-48). `None` when the result is the same number (the spelling is kept).
pub fn stepped(value: &str, step: f64, integer: bool, steps: f64) -> Option<String> {
    let step = Dec::from_f64(if step > 0. { step } else { 1. })?;
    let delta = step.mul(Dec::from_f64(steps)?)?.round_even(10);
    let delta = if integer {
        let whole = delta.round_away(0);
        if whole.is_zero() {
            let one = Dec { mantissa: 1, scale: 0 };
            let rounded = step.round_even(0).abs();
            let least = if rounded.cmp(one).is_lt() { one } else { rounded };
            if steps < 0. { least.negated() } else { least }
        } else {
            whole
        }
    } else {
        delta
    };
    let current = parse(value);
    let next = current.unwrap_or(Dec::ZERO).add(delta)?;
    if current.is_some_and(|c| c.same(next)) {
        return None;
    }
    Some(next.format())
}

/// What a typed number commits (AP-PROP-48): thousands separators are dropped from a number written with them, and
/// the number is written `0.####…`. `Err` when it isn't a number; `Ok(None)` when it's the number already held.
pub fn committed(value: &str, typed: &str) -> Result<Option<String>, ()> {
    let typed = typed.trim();
    let plain = if is_thousands(typed) { typed.replace(',', "") } else { typed.to_owned() };
    let n = parse(&plain).ok_or(())?;
    if parse(value).is_some_and(|c| c.same(n)) {
        return Ok(None);
    }
    Ok(Some(n.format()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prop_46_a_number_out_of_range_is_stepped_and_committed_as_it_is_never_clamped() {
        // The range is the field's to flag; the arithmetic never bounds a value.
        assert_eq!(committed("5", "5000"), Ok(Some("5000".to_owned())));
        assert_eq!(stepped("999", 1., false, 5.).as_deref(), Some("1004"));
        assert_eq!(stepped("-0.5", 1., false, -3.).as_deref(), Some("-3.5"));
    }

    #[test]
    fn ap_prop_47_steps_in_decimal_without_residue() {
        assert_eq!(stepped("0.1", 0.01, false, 1.).as_deref(), Some("0.11"));
        assert_eq!(stepped("0.2", 0.1, false, 1.).as_deref(), Some("0.3"));
        // The delta moves, not a grid: Ctrl+↑ on 0.1 with a step of 1 is 1.1.
        assert_eq!(stepped("0.1", 1., false, 1.).as_deref(), Some("1.1"));
        assert_eq!(stepped("1", 0.05, false, -10.).as_deref(), Some("0.5"));
        assert_eq!(stepped("2.5", 0.1, false, 0.1).as_deref(), Some("2.51"));
        assert_eq!(stepped("1", 1., false, -1.).as_deref(), Some("0"));
        assert_eq!(stepped("0", 0.25, false, -1.).as_deref(), Some("-0.25"));
    }

    #[test]
    fn ap_prop_47_integers_round_away_from_zero_and_move_at_least_one() {
        assert_eq!(stepped("10", 1., true, 1.).as_deref(), Some("11"));
        // Alt (a tenth of a step) still moves one.
        assert_eq!(stepped("10", 1., true, 0.1).as_deref(), Some("11"));
        assert_eq!(stepped("10", 1., true, -0.1).as_deref(), Some("9"));
        // Half a step of 5 rounds to one whole unit, away from zero.
        assert_eq!(stepped("10", 5., true, 0.1).as_deref(), Some("11"));
        assert_eq!(stepped("10", 5., true, 1.).as_deref(), Some("15"));
        assert_eq!(stepped("10", 1., true, 0.5).as_deref(), Some("11"));
        assert_eq!(stepped("10", 1., true, -10.).as_deref(), Some("0"));
    }

    #[test]
    fn ap_prop_47_the_same_number_keeps_its_spelling() {
        assert_eq!(stepped("0.50", 0.0000000000001, false, 1.), None);
        assert_eq!(committed("0.50", "0.5"), Ok(None));
        assert_eq!(committed("1", "1.0"), Ok(None));
    }

    #[test]
    fn ap_prop_47_new_values_print_without_exponent_or_trailing_zeros() {
        assert_eq!(Dec::from_f64(1e-7).map(Dec::format).as_deref(), Some("0.0000001"));
        assert_eq!(committed("0", "1.50"), Ok(Some("1.5".into())));
        assert_eq!(committed("0", "1e3"), Ok(Some("1000".into())));
        assert_eq!(committed("0", "-0.000"), Ok(None));
        assert_eq!(committed("0", " 2.25 "), Ok(Some("2.25".into())));
    }

    #[test]
    fn ap_prop_48_thousands_commas_are_dropped_and_a_decimal_comma_is_refused() {
        assert_eq!(committed("0", "1,000"), Ok(Some("1000".into())));
        assert_eq!(committed("0", "-12,345.5"), Ok(Some("-12345.5".into())));
        assert_eq!(committed("0", "0,5"), Err(()));
        assert_eq!(committed("0", "abc"), Err(()));
        assert!(is_thousands("1,000,000") && !is_thousands("1000,000") && !is_thousands("1,00"));
    }

    #[test]
    fn ap_prop_48_stepping_a_non_number_starts_from_zero() {
        assert_eq!(stepped("abc", 1., false, 1.).as_deref(), Some("1"));
        assert_eq!(stepped("", 0.5, false, -1.).as_deref(), Some("-0.5"));
    }

    #[test]
    fn ap_prop_07_step_sizes() {
        let mut def = PropertyDef::new("k", "K", "C", ap_gdf::PropertyKind::Number, "");
        def.step = 0.;
        assert_eq!(step_of(&def), 0.1);
        def.max = 1000.;
        assert_eq!(step_of(&def), 1.);
        def.max = 1.;
        assert_eq!(step_of(&def), 0.01);
        def.max = 0.001;
        assert_eq!(step_of(&def), 0.001);
        def.is_integer = true;
        assert_eq!(step_of(&def), 1.);
        def.step = 5.;
        assert_eq!(step_of(&def), 5.);
    }

    #[test]
    fn decimal_rounding_ties() {
        let d = parse("2.5").unwrap();
        assert_eq!(d.round_even(0).format(), "2");
        assert_eq!(d.round_away(0).format(), "3");
        assert_eq!(parse("-2.5").unwrap().round_away(0).format(), "-3");
        assert_eq!(parse("0.123456789055").unwrap().round_even(10).format(), "0.1234567891");
    }
}
