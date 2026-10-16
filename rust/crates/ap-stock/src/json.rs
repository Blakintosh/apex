//! Tolerant readers for the helper's JSON, as `StockDepNode.Str`, `Int`, `Bool` and friends were: a missing key or a
//! value of another kind reads as empty, zero or false, never as a failure. The parsers that must fail on a wrong
//! shape check it themselves ([`require_object`]).

use serde_json::Value;

use crate::error::StockError;

pub(crate) fn str(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

pub(crate) fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn int(v: &Value, key: &str) -> i32 {
    v.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or(0)
}

pub(crate) fn long(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

pub(crate) fn boolean(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

/// The string elements of an array (other elements are skipped); empty when the key is not an array.
pub(crate) fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// `v[key]` when it is an object, else Null (so reading through it yields empty values).
pub(crate) fn object<'a>(v: &'a Value, key: &str) -> &'a Value {
    match v.get(key) {
        Some(o) if o.is_object() => o,
        _ => &Value::Null,
    }
}

/// The elements of `v[key]` when it is an array.
pub(crate) fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// What C# reported when it read a field from an answer of the wrong shape: the request fails visibly with the words a
/// user can act on (AP-LIB-03).
pub(crate) fn unreadable(method: &str, detail: &str) -> StockError {
    StockError::helper(format!(
        "The stock helper's answer to {method} isn't one this Apex reads ({detail}). Check that stocklib.exe matches Apex."
    ))
}

/// The answer as an object, or the AP-LIB-03 failure.
pub(crate) fn require_object<'a>(method: &str, answer: &'a Value) -> Result<&'a Value, StockError> {
    if answer.is_object() { Ok(answer) } else { Err(unreadable(method, "it is not an object")) }
}
