//! Script values and the coercions between them (C# `GdfValue`, `GdfConcat`). A deffile's variables are dynamically
//! typed in practice: an entry's value is text, a counter is an integer, and `"key" + i` concatenates. Every
//! coercion here reproduces the C#'s result text exactly, since keys and defaults are built from them.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crate::lex::Literal;
use crate::num::{Style, format_double, parse_double, parse_leading_int};
use crate::text::utf16_len;

/// The longest string a script may build, in UTF-16 units: past it the run stops rather than the process running
/// out of memory.
pub const MAX_CHARS: usize = 16 * 1024 * 1024;

/// What .NET prints for an array value (`List<object?>.ToString()`), which a script can concatenate.
pub const ARRAY_TYPE_NAME: &str = "System.Collections.Generic.List`1[System.Object]";

/// A shared, mutable script array: arrays are reference values, so `a = b; a.insertLast(x)` changes both.
pub type Array = Rc<RefCell<Vec<Value>>>;

/// A host object a script calls methods on: the recording asset, an entry's control, a button's asset.
pub trait Host {
    /// Calls `method` with already-finished arguments (no string under construction). An error stops the run.
    fn invoke(self: Rc<Self>, method: &str, args: &[Value]) -> Result<Value, HostError>;

    /// What the C# object's `ToString()` printed (its type's full name), for a script that concatenates one.
    fn type_name(&self) -> &'static str;
}

/// A host call that failed and stops the script (a techsetdef that could not be read, a question that could not be
/// put, a value too long to write).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct HostError(pub String);

/// A script value.
#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Arc<str>),
    /// A string being built by repeated `+=` (see [`Concat`]).
    Concat(Rc<Concat>),
    Array(Array),
    Host(Rc<dyn Host>),
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(d) => write!(f, "{d}f"),
            Value::Str(s) => write!(f, "{s:?}"),
            Value::Concat(c) => write!(f, "{:?}", c.to_str()),
            Value::Array(a) => f.debug_list().entries(a.borrow().iter()).finish(),
            Value::Host(h) => write!(f, "<{}>", h.type_name()),
        }
    }
}

impl From<&Literal> for Value {
    fn from(l: &Literal) -> Self {
        match l {
            Literal::Int(i) => Value::Int(*i),
            Literal::Float(d) => Value::Float(*d),
            Literal::Str(s) => Value::Str(s.clone()),
            Literal::Bool(b) => Value::Bool(*b),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s.into())
    }
}

impl Value {
    /// `GdfValue.AsString`.
    pub fn as_str(&self) -> Arc<str> {
        match self {
            Value::Null => "".into(),
            Value::Str(s) => s.clone(),
            Value::Concat(c) => c.to_str(),
            Value::Bool(b) => if *b { "1" } else { "0" }.into(),
            Value::Int(i) => i.to_string().into(),
            Value::Float(d) => format_double(*d).into(),
            Value::Array(_) => ARRAY_TYPE_NAME.into(),
            Value::Host(h) => h.type_name().into(),
        }
    }

    /// `GdfValue.AsBool`: a string is true unless empty, "0" or "false"; arrays and hosts are true.
    pub fn as_bool(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(d) => *d != 0.0,
            Value::Str(s) => str_as_bool(s),
            Value::Concat(c) => str_as_bool(&c.to_str()),
            Value::Array(_) | Value::Host(_) => true,
        }
    }

    /// `GdfValue.AsLong`: a float truncates (saturating, NaN 0), a string gives its leading integer.
    pub fn as_long(&self) -> i64 {
        match self {
            Value::Null | Value::Array(_) | Value::Host(_) => 0,
            Value::Bool(b) => i64::from(*b),
            Value::Int(i) => *i,
            Value::Float(d) => *d as i64,
            Value::Str(s) => parse_leading_int(s),
            Value::Concat(c) => parse_leading_int(&c.to_str()),
        }
    }

    /// `GdfValue.AsDouble`: a string parses with `NumberStyles.Any` (0 when it doesn't).
    pub fn as_double(&self) -> f64 {
        match self {
            Value::Null | Value::Array(_) | Value::Host(_) => 0.0,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Int(i) => *i as f64,
            Value::Float(d) => *d,
            Value::Str(s) => str_as_double(s),
            Value::Concat(c) => str_as_double(&c.to_str()),
        }
    }

    /// A script string, plain or still being built.
    pub fn is_string(&self) -> bool {
        matches!(self, Value::Str(_) | Value::Concat(_))
    }

    /// The value with a string under construction finished (C# `Finish`); arrays are finished in place.
    pub fn finish(&self) -> Value {
        match self {
            Value::Concat(c) => Value::Str(c.to_str()),
            Value::Array(a) => {
                for v in a.borrow_mut().iter_mut() {
                    if matches!(v, Value::Concat(_) | Value::Array(_)) {
                        *v = v.finish();
                    }
                }
                self.clone()
            }
            other => other.clone(),
        }
    }
}

pub(crate) fn str_as_bool(s: &str) -> bool {
    !s.is_empty() && s != "0" && s != "false"
}

pub(crate) fn str_as_double(s: &str) -> f64 {
    parse_double(s, Style::Any).unwrap_or(0.0)
}

/// Stops a run when joining `length` UTF-16 units would pass [`MAX_CHARS`].
pub fn check_length(length: usize) -> Result<(), crate::interp::RuntimeError> {
    if length > MAX_CHARS { Err(crate::interp::RuntimeError::StringTooLong) } else { Ok(()) }
}

/// A script string built up by repeated `s += x`. Deffiles build combo option lists that way (xanim's 60-option
/// notetrack list, about 150 times per asset), and copying the whole prefix on every append is quadratic. Each
/// value is an immutable prefix of a buffer that only grows: extending the newest value appends in place; extending
/// an older one (an alias kept from before a later append) copies, so no value ever sees another's appends.
pub struct Concat {
    buffer: Rc<RefCell<String>>,
    /// The prefix length in bytes.
    len: usize,
    /// The prefix length in UTF-16 units (what the length cap counts).
    units: usize,
    flat: OnceCell<Arc<str>>,
}

/// Below this many UTF-16 units a plain concatenation is cheaper than a builder.
const CONCAT_MIN: usize = 128;

impl Concat {
    fn new(buffer: Rc<RefCell<String>>, units: usize) -> Rc<Concat> {
        let len = buffer.borrow().len();
        Rc::new(Concat { buffer, len, units, flat: OnceCell::new() })
    }

    /// The finished string.
    pub fn to_str(&self) -> Arc<str> {
        self.flat.get_or_init(|| self.buffer.borrow()[..self.len].into()).clone()
    }

    /// The length in bytes.
    pub fn byte_len(&self) -> usize {
        self.len
    }

    /// `head` (a script string, or anything coerced to one) followed by `tail`.
    pub fn append(head: &Value, tail: &str) -> Result<Value, crate::interp::RuntimeError> {
        let tail_units = utf16_len(tail);
        if let Value::Concat(c) = head {
            check_length(c.units + tail_units)?;
            if tail.is_empty() {
                return Ok(head.clone());
            }
            if c.len == c.buffer.borrow().len() {
                c.buffer.borrow_mut().push_str(tail);
                return Ok(Value::Concat(Concat::new(c.buffer.clone(), c.units + tail_units)));
            }
            let mut copy = String::with_capacity(c.len + tail.len());
            copy.push_str(&c.buffer.borrow()[..c.len]);
            copy.push_str(tail);
            return Ok(Value::Concat(Concat::new(Rc::new(RefCell::new(copy)), c.units + tail_units)));
        }
        let s = head.as_str();
        let units = utf16_len(&s) + tail_units;
        check_length(units)?;
        if units < CONCAT_MIN {
            let mut joined = String::with_capacity(s.len() + tail.len());
            joined.push_str(&s);
            joined.push_str(tail);
            return Ok(Value::Str(joined.into()));
        }
        let mut buffer = String::with_capacity((2 * (s.len() + tail.len())).max(256));
        buffer.push_str(&s);
        buffer.push_str(tail);
        Ok(Value::Concat(Concat::new(Rc::new(RefCell::new(buffer)), units)))
    }
}

/// A value a host keeps after the call that handed it over (an entry's default or current value). Script arrays and
/// host objects are kept as the only things a host ever does with them: coerce them.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Scalar {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Arc<str>),
    /// An array or host object, by what it prints as.
    Object(&'static str),
}

impl From<&Value> for Scalar {
    fn from(v: &Value) -> Self {
        match v {
            Value::Null => Scalar::Null,
            Value::Bool(b) => Scalar::Bool(*b),
            Value::Int(i) => Scalar::Int(*i),
            Value::Float(d) => Scalar::Float(*d),
            Value::Str(s) => Scalar::Str(s.clone()),
            Value::Concat(c) => Scalar::Str(c.to_str()),
            Value::Array(_) => Scalar::Object(ARRAY_TYPE_NAME),
            Value::Host(h) => Scalar::Object(h.type_name()),
        }
    }
}

impl Scalar {
    pub fn str(s: &str) -> Scalar {
        Scalar::Str(s.into())
    }

    /// The value as a script sees it again.
    pub fn to_value(&self) -> Value {
        match self {
            Scalar::Null => Value::Null,
            Scalar::Bool(b) => Value::Bool(*b),
            Scalar::Int(i) => Value::Int(*i),
            Scalar::Float(d) => Value::Float(*d),
            Scalar::Str(s) => Value::Str(s.clone()),
            Scalar::Object(name) => Value::Str((*name).into()),
        }
    }

    pub fn as_str(&self) -> Arc<str> {
        match self {
            Scalar::Object(name) => (*name).into(),
            other => other.to_value().as_str(),
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Scalar::Object(_) => true,
            other => other.to_value().as_bool(),
        }
    }

    pub fn as_long(&self) -> i64 {
        match self {
            Scalar::Object(_) => 0,
            other => other.to_value().as_long(),
        }
    }

    pub fn as_double(&self) -> f64 {
        match self {
            Scalar::Object(_) => 0.0,
            other => other.to_value().as_double(),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Scalar::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coercions_match_gdf_value() {
        assert_eq!(&*Value::Bool(true).as_str(), "1");
        assert_eq!(&*Value::Float(2.0).as_str(), "2");
        assert_eq!(&*Value::Float(0.25).as_str(), "0.25");
        assert_eq!(&*Value::Null.as_str(), "");
        assert_eq!(&*Value::Array(Rc::default()).as_str(), ARRAY_TYPE_NAME);
        assert!(!Value::from("false").as_bool());
        assert!(!Value::from("0").as_bool());
        assert!(Value::from("no").as_bool());
        assert!(Value::Array(Rc::default()).as_bool());
        assert_eq!(Value::from(" 42abc").as_long(), 42);
        assert_eq!(Value::Float(-2.9).as_long(), -2);
        assert_eq!(Value::Float(f64::NAN).as_long(), 0);
        assert_eq!(Value::from("1,5").as_double(), 15.0);
        assert_eq!(Value::from("x").as_double(), 0.0);
    }

    #[test]
    fn concat_appends_in_place_and_aliases_stay_put() {
        let long = "x".repeat(130);
        let a = Concat::append(&Value::from(long.as_str()), "a").unwrap();
        assert!(matches!(a, Value::Concat(_)));
        let b = Concat::append(&a, "b").unwrap();
        // Extending the older value copies; b is unaffected.
        let c = Concat::append(&a, "c").unwrap();
        assert_eq!(&*b.as_str(), format!("{long}ab"));
        assert_eq!(&*c.as_str(), format!("{long}ac"));
        assert_eq!(&*a.as_str(), format!("{long}a"));
        // Short joins stay plain strings.
        assert!(matches!(Concat::append(&Value::from("a"), "b").unwrap(), Value::Str(_)));
    }

    #[test]
    fn length_cap_stops_the_run() {
        assert!(check_length(MAX_CHARS).is_ok());
        assert!(check_length(MAX_CHARS + 1).is_err());
    }
}
