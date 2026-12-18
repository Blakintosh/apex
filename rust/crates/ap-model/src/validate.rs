//! Schema-driven value validation (C# `Services/Validator.cs`): the answer to finding out from the linker. A value is
//! fine (`None`) or it has one short human-readable problem. Nothing here touches the disk: whether an asset or a file
//! exists is asked of a [`Lookup`] the caller fills from its index, its shipped-asset list and its background file
//! probe.
//!
//! Numbers are read by one parser, [`parse_number`], here and in the search (`prop:damage>=0.5`, `is:off-default`), so
//! a value is a number for the validator exactly when it is one for the query. It is the invariant culture's: a
//! decimal point, never a decimal comma.

use std::sync::Arc;

use ap_gdf::runtime::{PropertyRule, SchemaOverlay};
use ap_gdf::{AssetSchema, CiMap, PropertyDef, PropertyKind, PropertyTextEditor};

use crate::lines;

/// What validation needs to know that only the app can say.
pub trait Lookup {
    /// An asset of `ref_type` named `name` is in the index now.
    fn asset_exists(&self, ref_type: &str, name: &str) -> bool;

    /// The game ships a `ref_type` named `name` (it is in no loaded GDT, but it is not missing).
    fn shipped(&self, _ref_type: &str, _name: &str) -> bool {
        false
    }

    /// The file field's problem ("No file at ..."), from the background-checked cache; `None` when there is none or
    /// it is not known yet. Never reads the disk itself.
    fn file_problem(&self, _def: &PropertyDef, _value: &str) -> Option<String> {
        None
    }
}

/// A plain existence test is a lookup that ships nothing and checks no files.
impl<F: Fn(&str, &str) -> bool> Lookup for F {
    fn asset_exists(&self, ref_type: &str, name: &str) -> bool {
        self(ref_type, name)
    }
}

/// .NET's white space for number parsing: tab to carriage return, and space.
fn is_number_white(b: u8) -> bool {
    matches!(b, 9..=13 | b' ')
}

/// A number the way the invariant culture reads one: optional white space, a sign, digits with an optional decimal
/// point, an optional exponent, optional white space (`double.TryParse(s, NumberStyles.Float, InvariantCulture)`).
/// `NaN` and `Infinity` (either sign, any case) read as the numbers .NET calls them.
///
/// 0.4.4 validated with `NumberStyles.Any`, which reads `,` as a group separator, so `0,5` was five, a number, valid;
/// the editor's commit parsed another way. There is one parser now and it has no thousands separator, currency or
/// trailing sign: `0,5` is not a number. Allocates nothing for the common cases (a number, or text that is plainly
/// not one).
pub fn parse_number(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut start = 0;
    let mut end = b.len();
    while start < end && is_number_white(b[start]) {
        start += 1;
    }
    while end > start && is_number_white(b[end - 1]) {
        end -= 1;
    }
    let t = &b[start..end];
    let mut i = 0;
    if matches!(t.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    match t.get(i) {
        Some(b'0'..=b'9' | b'.') => {}
        // Only the words (and the ∞ sign) can follow; anything else is plainly text.
        Some(b'i' | b'I' | b'n' | b'N') | Some(0xE2) => return ap_gdf::num::parse_double(s, ap_gdf::num::Style::Float),
        _ => return None,
    }
    let mut digits = false;
    while matches!(t.get(i), Some(b'0'..=b'9')) {
        digits = true;
        i += 1;
    }
    if t.get(i) == Some(&b'.') {
        i += 1;
        while matches!(t.get(i), Some(b'0'..=b'9')) {
            digits = true;
            i += 1;
        }
    }
    if !digits {
        return None;
    }
    if matches!(t.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(t.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let exp_start = j;
        while matches!(t.get(j), Some(b'0'..=b'9')) {
            j += 1;
        }
        if j == exp_start {
            return None;
        }
        i = j;
    }
    if i != t.len() {
        return None;
    }
    // The grammar above is Rust's own, so this cannot fail; the bytes are ASCII, hence a char boundary.
    s[start..end].parse().ok()
}

/// `n` as `ToString("0.###", InvariantCulture)`: at most three decimals, none when whole. .NET rounds a custom format
/// from the value's 15 significant digits, half away from zero, so `1.2345` prints `1.235` (its exact binary value is a
/// hair under).
pub fn format_range_bound(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let sign = if n.is_sign_negative() { "-" } else { "" };
    if n == 0.0 {
        return format!("{sign}0");
    }
    // 15 significant digits and the power of ten of the first: n = d.ddd… × 10^exp.
    let text = format!("{:.14e}", n.abs());
    let (mantissa, exp) = text.split_once('e').unwrap_or((text.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mut digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // Digits before the point, and how many digits survive three decimals.
    let scale = exp + 1;
    let keep = scale + 3;
    if keep < 0 {
        return format!("{sign}0");
    }
    let keep = keep as usize;
    let mut scale = scale;
    if keep < digits.len() {
        let up = digits[keep] >= 5;
        digits.truncate(keep);
        if up {
            let mut i = keep;
            loop {
                if i == 0 {
                    digits.insert(0, 1);
                    scale += 1;
                    break;
                }
                i -= 1;
                if digits[i] == 9 {
                    digits[i] = 0;
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        }
    }
    let mut int = String::new();
    let mut frac = String::new();
    for (i, d) in digits.iter().enumerate() {
        let c = char::from(b'0' + d);
        if (i as i32) < scale { int.push(c) } else { frac.push(c) }
    }
    // Digits cut off by a short digit string are zeros before the point; zeros after it are padding.
    for _ in digits.len() as i32..scale {
        int.push('0');
    }
    if scale <= 0 {
        frac.insert_str(0, &"0".repeat((-scale) as usize));
    }
    let frac = frac.trim_end_matches('0');
    let int = if int.is_empty() { "0" } else { int.as_str() };
    if frac.is_empty() && int.trim_start_matches('0').is_empty() {
        return format!("{sign}0");
    }
    if frac.is_empty() { format!("{sign}{int}") } else { format!("{sign}{int}.{frac}") }
}

/// A value's problem under its property definition, or `None` when it is fine.
///
/// `files` also flags a file field whose file is missing (from the cache behind [`Lookup::file_problem`]). `options`
/// is a choice's options for this asset (the deffile can build them per asset, as image's `compressionMethod` does for
/// a diffuse map); the schema's own list when `None`.
pub fn check(
    def: &PropertyDef,
    value: &str,
    env: &dyn Lookup,
    files: bool,
    options: Option<&[String]>,
) -> Option<String> {
    match def.kind {
        PropertyKind::Number => {
            let Some(n) = parse_number(value) else {
                return if value.is_empty() { None } else { Some(format!("‘{value}’ is not a number")) };
            };
            if def.has_range() && (n < def.min || n > def.max) {
                return Some(format!(
                    "{value} is outside {}–{}",
                    format_range_bound(def.min),
                    format_range_bound(def.max)
                ));
            }
            None
        }
        PropertyKind::Toggle => {
            if matches!(value, "0" | "1" | "") {
                None
            } else {
                Some(format!("‘{value}’ should be 0 or 1"))
            }
        }
        PropertyKind::Choice => {
            let options = options.unwrap_or(&def.choices);
            if value.is_empty() || options.is_empty() {
                return None;
            }
            if def.key == "surfaceType" && value == "<error>" {
                return Some(
                    "Pick another option: <error> means nothing was chosen, and the build rejects it".to_owned(),
                );
            }
            if options.iter().any(|c| ap_gdf::ci::eq_ignore_case(c, value)) {
                None
            } else {
                Some(format!("‘{value}’ isn't one of this property's options"))
            }
        }
        PropertyKind::AssetRef => {
            if value.is_empty() {
                return None;
            }
            if env.asset_exists(&def.ref_type, value) || env.shipped(&def.ref_type, value) {
                None
            } else {
                Some(format!("No {} named ‘{value}’", def.ref_type))
            }
        }
        PropertyKind::Text if def.text_editor == PropertyTextEditor::Lines => lines::problem(def, value, env),
        PropertyKind::Text => {
            if files {
                env.file_problem(def, value)
            } else {
                None
            }
        }
    }
}

/// What the problem count needs of an asset (the store's record implements it).
pub trait ProblemRecord {
    fn type_name(&self) -> &str;
    fn name(&self) -> &str;
    /// The asset's parent template, if it has one.
    fn parent(&self) -> Option<&str>;
    /// Each property the asset itself holds, in file order.
    fn each_property(&self, visit: &mut dyn FnMut(&str, &str));
}

/// What the asset inherits: each key from the nearest ancestor holding it; `None` without a parent. A cycle in the
/// chain, or a parent that is not loaded, ends it where it stands.
pub fn parent_values<'r, R: ProblemRecord>(
    record: &R,
    resolve: &dyn Fn(&str, &str) -> Option<&'r R>,
) -> Option<CiMap<String>> {
    record.parent()?;
    let mut values = CiMap::new();
    let mut seen = ap_gdf::CiSet::new();
    seen.add(record.name());
    let mut cur_parent = record.parent().map(str::to_owned);
    while let Some(parent_name) = cur_parent.take() {
        if !seen.add(&parent_name) {
            break;
        }
        let Some(parent) = resolve(record.type_name(), &parent_name) else { break };
        parent.each_property(&mut |k, v| {
            values.try_add(k, v.to_owned());
        });
        cur_parent = parent.parent().map(str::to_owned);
    }
    Some(values)
}

/// The per-asset rules a deffile run produced: whether APE shows each property and which choices it offers.
pub trait Rules {
    fn rule(&self, key: &str) -> Option<&PropertyRule>;
}

impl Rules for SchemaOverlay {
    fn rule(&self, key: &str) -> Option<&PropertyRule> {
        self.rules.get(key)
    }
}

impl Rules for Arc<SchemaOverlay> {
    fn rule(&self, key: &str) -> Option<&PropertyRule> {
        self.rules.get(key)
    }
}

impl Rules for CiMap<PropertyRule> {
    fn rule(&self, key: &str) -> Option<&PropertyRule> {
        self.get(key)
    }
}

/// How many problems an asset has, by the one rule every count in Apex follows (the editor's Problems view and tab,
/// the rail, the Explorer's warning mark, `is:problems` and the status bar): a property the deffile shows for this
/// asset whose value, its own or else the one it inherits or defaults to, fails [`check`] against the options the
/// deffile offers this asset. A property the deffile hides for the asset's current values is no problem: nobody can
/// see or fix it there, and APE doesn't save it.
///
/// `overlay` runs the deffile over the asset's effective values (its own over its parent chain) and answers `None`
/// for "show everything" (`GdfRuntime::evaluate_overlay` does exactly this).
pub fn count_problems<'r, R: ProblemRecord, O: Rules>(
    record: &'r R,
    schema: Option<&AssetSchema>,
    resolve: &dyn Fn(&str, &str) -> Option<&'r R>,
    env: &dyn Lookup,
    overlay: &dyn Fn(&CiMap<String>) -> Option<O>,
) -> usize {
    let Some(schema) = schema else { return 0 };
    let mut effective = parent_values(record, resolve).unwrap_or_default();
    record.each_property(&mut |k, v| effective.insert(k, v.to_owned()));
    let overlay = overlay(&effective);
    let mut count = 0;
    for def in &schema.properties {
        let rule = overlay.as_ref().and_then(|o| o.rule(&def.key));
        let visible = rule.map_or(def.default_visible, |r| r.visible);
        if !visible {
            continue;
        }
        let value = effective.get(&def.key).map_or(def.default.as_str(), String::as_str);
        let options = if def.kind == PropertyKind::Choice { rule.and_then(|r| r.choices.as_deref()) } else { None };
        if check(def, value, env, true, options).is_some() {
            count += 1;
        }
    }
    count
}
