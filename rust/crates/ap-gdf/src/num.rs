//! Numbers as .NET reads and prints them with the invariant culture. Script values cross between text and numbers
//! constantly (an entry's value is a string, `GetEntryFloat` parses it, `"cg" + 1.5` prints it), and every one of
//! those conversions has to land on the same text the C# produced, or keys and defaults drift.

/// Which `NumberStyles` a parse accepts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    /// `NumberStyles.Float`: surrounding white space, a leading sign, a decimal point and an exponent.
    Float,
    /// `NumberStyles.Float | AllowThousands`: what `double.Parse(s)` takes by default.
    FloatThousands,
    /// `NumberStyles.Any`: also a trailing sign, parentheses for negative, `,` group separators and `¤`.
    Any,
}

/// .NET's white space for number parsing: tab to carriage return, and space.
fn is_number_white(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ')
}

/// `double.TryParse(s, style, InvariantCulture)`. Overflow gives infinity, as .NET Core does.
pub fn parse_double(s: &str, style: Style) -> Option<f64> {
    let any = style == Style::Any;
    let thousands = style != Style::Float;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut negative = false;
    let mut signed = false;
    let mut paren = false;
    let mut currency = false;

    // Leading: white space, one sign, one '(' (Any), one currency symbol (Any).
    while i < chars.len() {
        let c = chars[i];
        if is_number_white(c) && !signed {
            i += 1;
        } else if (c == '+' || c == '-') && !signed && !paren {
            signed = true;
            negative = c == '-';
            i += 1;
        } else if any && c == '(' && !signed && !paren {
            paren = true;
            signed = true;
            negative = true;
            i += 1;
        } else if any && c == '¤' && !currency {
            currency = true;
            i += 1;
        } else {
            break;
        }
    }

    let mut mantissa = String::new();
    let mut digits = false;
    let mut decimal = false;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            mantissa.push(c);
            digits = true;
        } else if c == '.' && !decimal {
            decimal = true;
            mantissa.push('.');
        } else if thousands && c == ',' && digits && !decimal {
            // A group separator: skipped.
        } else {
            break;
        }
        i += 1;
    }

    if !digits {
        return parse_symbol(s);
    }

    let mut exponent = String::new();
    if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
        let mut j = i + 1;
        let mut exp = String::from("e");
        if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
            exp.push(chars[j]);
            j += 1;
        }
        let start = j;
        while j < chars.len() && chars[j].is_ascii_digit() {
            exp.push(chars[j]);
            j += 1;
        }
        if j > start {
            exponent = exp;
            i = j;
        }
    }

    // Trailing: white space, a trailing sign (Any, when none led), ')' closing a '(', a currency symbol (Any).
    while i < chars.len() {
        let c = chars[i];
        if is_number_white(c) {
            i += 1;
        } else if any && (c == '+' || c == '-') && !signed {
            signed = true;
            negative = c == '-';
            i += 1;
        } else if paren && c == ')' {
            paren = false;
            i += 1;
        } else if any && c == '¤' && !currency {
            currency = true;
            i += 1;
        } else {
            return None;
        }
    }
    if paren {
        return None;
    }

    let text = format!("{mantissa}{exponent}");
    let value: f64 = text.parse().ok()?;
    Some(if negative { -value } else { value })
}

/// The named values .NET accepts when no number parses: NaN and infinity, either sign, any case.
fn parse_symbol(s: &str) -> Option<f64> {
    let t = s.trim_matches(is_number_white).to_lowercase();
    let (negative, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(&t)),
    };
    let value = match body {
        "nan" => f64::NAN,
        "infinity" | "∞" => f64::INFINITY,
        _ => return None,
    };
    Some(if negative { -value } else { value })
}

/// The decimal digits and exponent of `d` (finite, non-zero) at `precision` significant digits, or the shortest
/// round-trip digits when `precision` is `None`. The value is `0.d1d2d3… × 10^(exp + 1)`, as .NET's number buffer
/// holds it: `exp + 1` is its scale.
fn digits_of(d: f64, precision: Option<usize>) -> (Vec<u8>, i32) {
    let text = match precision {
        Some(p) => format!("{:.*e}", p.saturating_sub(1), d.abs()),
        None => format!("{:e}", d.abs()),
    };
    let (mantissa, exp) = text.split_once('e').unwrap_or((text.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mut digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    (digits, exp)
}

/// `GdfValue.FormatDouble`: how a script prints a float. Integral values below 1e15 print as integers; others use
/// the custom format `0.################`, which .NET renders from 15 significant digits rounded to 16 decimals,
/// never in exponent form (a negative value that rounds to nothing prints "-0"). NaN and infinity print as "0".
pub fn format_double(d: f64) -> String {
    if !d.is_finite() {
        return "0".to_owned();
    }
    if d == d.floor() && d.abs() < 1e15 {
        return (d as i64).to_string();
    }
    let (mut digits, exp) = digits_of(d, Some(15));
    let scale = exp + 1; // digits before the decimal point
    // Round to 16 decimal places, half up on the digits (RoundNumber).
    // A negative value that rounds away entirely keeps its sign ("-0"), as .NET's custom format does.
    let zero = if d < 0.0 { "-0" } else { "0" };
    let keep = scale + 16;
    if keep < 0 {
        return zero.to_owned();
    }
    let keep = keep as usize;
    let mut scale = scale;
    if digits.len() > keep {
        let round_up = digits[keep] >= 5;
        digits.truncate(keep);
        if round_up {
            let mut k = digits.len();
            loop {
                if k == 0 {
                    digits.insert(0, 1);
                    scale += 1;
                    break;
                }
                k -= 1;
                if digits[k] == 9 {
                    digits[k] = 0;
                } else {
                    digits[k] += 1;
                    break;
                }
            }
        }
        while digits.last() == Some(&0) {
            digits.pop();
        }
    }
    if digits.is_empty() {
        return zero.to_owned();
    }
    let mut out = String::new();
    if d < 0.0 {
        out.push('-');
    }
    push_fixed(&mut out, &digits, scale);
    out
}

/// Writes `0.digits × 10^scale` in fixed notation, with no trailing zeros after the point.
fn push_fixed(out: &mut String, digits: &[u8], scale: i32) {
    let digit = |i: usize| char::from(b'0' + digits.get(i).copied().unwrap_or(0));
    if scale <= 0 {
        out.push_str("0.");
        for _ in 0..(-scale) {
            out.push('0');
        }
        for i in 0..digits.len() {
            out.push(digit(i));
        }
        return;
    }
    let whole = scale as usize;
    for i in 0..whole {
        out.push(digit(i));
    }
    if digits.len() > whole {
        out.push('.');
        for i in whole..digits.len() {
            out.push(digit(i));
        }
    }
}

/// `d.ToString("R", InvariantCulture)`: the shortest text that round-trips, in exponent form (`1E+15`, `1E-05`)
/// when the decimal point would sit more than 17 digits in or more than 3 zeros out.
pub fn format_r(d: f64) -> String {
    if d.is_nan() {
        return "NaN".to_owned();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let mut out = String::new();
    if d.is_sign_negative() {
        out.push('-');
    }
    if d == 0.0 {
        out.push('0');
        return out;
    }
    let (digits, exp) = digits_of(d, None);
    let scale = exp + 1;
    if !(-3..=17).contains(&scale) {
        out.push(char::from(b'0' + digits[0]));
        if digits.len() > 1 {
            out.push('.');
            for &g in &digits[1..] {
                out.push(char::from(b'0' + g));
            }
        }
        out.push('E');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.unsigned_abs()));
    } else {
        push_fixed(&mut out, &digits, scale);
    }
    out
}

/// `GdfValue.ParseLeadingInt`: the integer a string starts with after trimming (an optional sign, then decimal
/// digits; "12px" is 12), or 0 when it starts with none. Overflow wraps, as the C# loop does.
pub fn parse_leading_int(s: &str) -> i64 {
    let t = s.trim();
    let mut chars = t.chars().peekable();
    let mut sign = 1i64;
    if let Some(&c) = chars.peek()
        && (c == '-' || c == '+')
    {
        if c == '-' {
            sign = -1;
        }
        chars.next();
    }
    let mut value = 0i64;
    let mut any = false;
    for c in chars {
        let Some(d) = c.to_digit(10) else { break };
        value = value.wrapping_mul(10).wrapping_add(i64::from(d));
        any = true;
    }
    if any { sign.wrapping_mul(value) } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_double_matches_the_scripts_concat() {
        assert_eq!(format_double(1.0), "1");
        assert_eq!(format_double(-3.0), "-3");
        assert_eq!(format_double(0.5), "0.5");
        assert_eq!(format_double(0.1 + 0.2), "0.3");
        assert_eq!(format_double(1.0 / 3.0), "0.333333333333333");
        assert_eq!(format_double(1e20), "100000000000000000000");
        assert_eq!(format_double(1.5e-10), "0.00000000015");
        assert_eq!(format_double(1e-20), "0");
        assert_eq!(format_double(-1e-20), "-0");
        assert_eq!(format_double(123_456_789.123_456_79), "123456789.123457");
        assert_eq!(format_double(1e301), format!("1{}", "0".repeat(301)));
        assert_eq!(format_double(f64::NAN), "0");
        assert_eq!(format_double(-0.0), "0");
        assert_eq!(format_double(123456.789), "123456.789");
    }

    #[test]
    fn format_r_switches_to_exponent_form_like_dotnet() {
        assert_eq!(format_r(1.0), "1");
        assert_eq!(format_r(0.1), "0.1");
        assert_eq!(format_r(1e14), "100000000000000");
        assert_eq!(format_r(1e15), "1000000000000000");
        assert_eq!(format_r(1e16), "10000000000000000");
        assert_eq!(format_r(1.5e16), "15000000000000000");
        assert_eq!(format_r(1e17), "1E+17");
        assert_eq!(format_r(1.2345678901234568e17), "1.2345678901234568E+17");
        assert_eq!(format_r(1.5e-5), "1.5E-05");
        assert_eq!(format_r(0.00012), "0.00012");
        assert_eq!(format_r(5e-324), "5E-324");
        assert_eq!(format_r(f64::MAX), "1.7976931348623157E+308");
        assert_eq!(format_r(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(format_r(0.0001), "0.0001");
        assert_eq!(format_r(0.00001), "1E-05");
        assert_eq!(format_r(-2.5), "-2.5");
        assert_eq!(format_r(-0.0), "-0");
        assert_eq!(format_r(1.2345678901234568e20), "1.2345678901234568E+20");
    }

    #[test]
    fn parse_double_styles() {
        assert_eq!(parse_double(" 1.5 ", Style::Float), Some(1.5));
        assert_eq!(parse_double(".5", Style::Float), Some(0.5));
        assert_eq!(parse_double("5.", Style::Float), Some(5.0));
        assert_eq!(parse_double("1e3", Style::Float), Some(1000.0));
        assert_eq!(parse_double("1e", Style::Float), None);
        assert_eq!(parse_double("1f", Style::Float), None);
        assert_eq!(parse_double("1,000", Style::Float), None);
        assert_eq!(parse_double("1,000", Style::Any), Some(1000.0));
        assert_eq!(parse_double("(5)", Style::Any), Some(-5.0));
        assert_eq!(parse_double("5-", Style::Any), Some(-5.0));
        assert_eq!(parse_double("abc", Style::Any), None);
        assert_eq!(parse_double("", Style::Any), None);
        assert!(parse_double("NaN", Style::Any).is_some_and(f64::is_nan));
        assert_eq!(parse_double("-Infinity", Style::Any), Some(f64::NEG_INFINITY));
    }

    #[test]
    fn leading_int() {
        assert_eq!(parse_leading_int(" 12px"), 12);
        assert_eq!(parse_leading_int("-7"), -7);
        assert_eq!(parse_leading_int("+3"), 3);
        assert_eq!(parse_leading_int("x1"), 0);
        assert_eq!(parse_leading_int("1.9"), 1);
    }
}
