//! The operators and built-in methods: arithmetic and comparison as the C# interpreter coerces them, and the string
//! and array methods deffiles call (`Find`, `Split`, `insertLast`…).

use std::cell::RefCell;
use std::rc::Rc;

use super::RuntimeError;
use crate::ast::BinaryOp;
use crate::text::{to_lower, to_upper, utf16_find, utf16_from, utf16_left, utf16_len};
use crate::value::Value;

/// `Arith`: integers (and bools, strings, null) as wrapping 64-bit arithmetic unless either side is a float.
/// Division by zero gives 0; `i64::MIN / -1` overflows as .NET's does.
pub(super) fn arith(l: &Value, r: &Value, op: BinaryOp) -> Result<Value, RuntimeError> {
    if !matches!(l, Value::Float(_)) && !matches!(r, Value::Float(_)) {
        let (a, b) = (l.as_long(), r.as_long());
        let v = match op {
            BinaryOp::Add => a.wrapping_add(b),
            BinaryOp::Sub => a.wrapping_sub(b),
            BinaryOp::Mul => a.wrapping_mul(b),
            BinaryOp::Div if b == 0 => 0,
            BinaryOp::Div => a.checked_div(b).ok_or(RuntimeError::Overflow)?,
            BinaryOp::Rem if b == 0 => 0,
            BinaryOp::Rem => a.checked_rem(b).ok_or(RuntimeError::Overflow)?,
            _ => 0,
        };
        return Ok(Value::Int(v));
    }
    let (a, b) = (l.as_double(), r.as_double());
    Ok(Value::Float(match op {
        BinaryOp::Add => a + b,
        BinaryOp::Sub => a - b,
        BinaryOp::Mul => a * b,
        BinaryOp::Div if b != 0.0 => a / b,
        BinaryOp::Rem if b != 0.0 => a % b,
        _ => 0.0,
    }))
}

/// `AreEqual`: as strings when either side is one (so `1 == "1"`), as bools when either is a bool, else as doubles.
pub(super) fn are_equal(l: &Value, r: &Value) -> bool {
    if l.is_string() || r.is_string() {
        // A string being built compares by length first.
        if let (Value::Concat(a), Value::Concat(b)) = (l, r)
            && a.byte_len() != b.byte_len()
        {
            return false;
        }
        return l.as_str() == r.as_str();
    }
    if matches!(l, Value::Bool(_)) || matches!(r, Value::Bool(_)) {
        return l.as_bool() == r.as_bool();
    }
    l.as_double() == r.as_double()
}

fn arg(args: &[Value], i: usize) -> Option<&Value> {
    args.get(i)
}

/// `(int)GdfValue.AsLong(v)`: the C# cast to `int` wraps.
pub(super) fn as_int(v: &Value) -> i32 {
    v.as_long() as i32
}

/// A string's methods. An unknown method answers "" (not null), as the C# did.
pub(super) fn string_method(s: &str, method: &str, args: &[Value]) -> Result<Value, RuntimeError> {
    Ok(match method {
        "ToInt" => Value::Int(Value::from(s).as_long()),
        "Length" => Value::Int(utf16_len(s) as i64),
        "MakeUpper" => Value::from(to_upper(s)),
        "MakeLower" => Value::from(to_lower(s)),
        "Left" => match arg(args, 0) {
            None => Value::from(s),
            Some(a) => {
                let n = (utf16_len(s) as i64).min(i64::from(as_int(a)));
                if n < 0 {
                    return Err(RuntimeError::LeftLength(n));
                }
                Value::from(utf16_left(s, n as usize))
            }
        },
        "Right" => {
            let len = utf16_len(s) as i64;
            let n = arg(args, 0).map_or(0, |a| i64::from(as_int(a))).min(len);
            if n < 0 {
                return Err(RuntimeError::RightStart);
            }
            Value::from(utf16_from(s, (len - n) as usize))
        }
        "Find" => {
            let needle = arg(args, 0).map_or_else(|| "".into(), Value::as_str);
            let start = arg(args, 1).map_or(0, |a| i64::from(as_int(a))).clamp(0, utf16_len(s) as i64);
            Value::Int(utf16_find(s, &needle, start as usize))
        }
        "Split" => {
            let sep = arg(args, 0).map_or_else(|| ",".into(), Value::as_str);
            let parts: Vec<Value> =
                if sep.is_empty() { vec![Value::from(s)] } else { s.split(&*sep).map(Value::from).collect() };
            Value::Array(Rc::new(RefCell::new(parts)))
        }
        "IsSpecified" => Value::Bool(!s.is_empty()),
        _ => Value::from(""),
    })
}

/// An array's methods; unknown ones answer null.
pub(super) fn array_method(list: &Rc<RefCell<Vec<Value>>>, method: &str, args: &[Value]) -> Value {
    match method {
        "length" => Value::Int(list.borrow().len() as i64),
        "insertLast" => {
            list.borrow_mut().push(arg(args, 0).cloned().unwrap_or_default());
            Value::Null
        }
        "insertAt" => {
            if let [at, item, ..] = args {
                let mut l = list.borrow_mut();
                let i = i64::from(as_int(at)).clamp(0, l.len() as i64) as usize;
                l.insert(i, item.clone());
            }
            Value::Null
        }
        "removeAt" => {
            if let Some(at) = arg(args, 0) {
                let mut l = list.borrow_mut();
                let i = as_int(at);
                if i >= 0 && (i as usize) < l.len() {
                    l.remove(i as usize);
                }
            }
            Value::Null
        }
        "removeLast" => {
            list.borrow_mut().pop();
            Value::Null
        }
        "resize" => {
            let mut l = list.borrow_mut();
            let n = arg(args, 0).map_or(l.len(), |a| as_int(a).max(0) as usize);
            l.resize(n, Value::Null);
            Value::Null
        }
        "find" => {
            let needle = arg(args, 0).cloned().unwrap_or_default();
            let l = list.borrow();
            Value::Int(l.iter().position(|v| are_equal(v, &needle)).map_or(-1, |i| i as i64))
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
#[allow(clippy::panic, reason = "a test fails by panicking on the wrong shape")]
mod tests {
    use super::*;

    #[test]
    fn integer_and_float_arithmetic() {
        assert!(matches!(arith(&Value::Int(7), &Value::Int(2), BinaryOp::Div), Ok(Value::Int(3))));
        assert!(matches!(arith(&Value::Int(7), &Value::Int(0), BinaryOp::Div), Ok(Value::Int(0))));
        assert!(matches!(arith(&Value::Int(-7), &Value::Int(3), BinaryOp::Rem), Ok(Value::Int(-1))));
        assert!(matches!(arith(&Value::from("5"), &Value::Bool(true), BinaryOp::Sub), Ok(Value::Int(4))));
        assert!(matches!(arith(&Value::Int(1), &Value::Float(0.5), BinaryOp::Add), Ok(Value::Float(f)) if f == 1.5));
        assert!(matches!(arith(&Value::Float(1.0), &Value::Int(0), BinaryOp::Div), Ok(Value::Float(f)) if f == 0.0));
        assert_eq!(arith(&Value::Int(i64::MIN), &Value::Int(-1), BinaryOp::Div).unwrap_err(), RuntimeError::Overflow);
        assert!(matches!(arith(&Value::Int(i64::MAX), &Value::Int(1), BinaryOp::Add), Ok(Value::Int(i64::MIN))));
    }

    #[test]
    fn equality_rules() {
        assert!(are_equal(&Value::Int(1), &Value::from("1")));
        assert!(are_equal(&Value::Float(1.0), &Value::from("1")));
        assert!(!are_equal(&Value::Float(1.5), &Value::from("1.50")));
        assert!(are_equal(&Value::Bool(true), &Value::Int(5)));
        assert!(are_equal(&Value::Null, &Value::Int(0)));
        assert!(!are_equal(&Value::Float(f64::NAN), &Value::Float(f64::NAN)));
    }

    #[test]
    fn string_methods() {
        let s = |m: &str, a: &[Value]| string_method("hello,world", m, a).unwrap().as_str().to_string();
        assert_eq!(s("Length", &[]), "11");
        assert_eq!(s("Left", &[Value::Int(5)]), "hello");
        assert_eq!(s("Left", &[Value::Int(50)]), "hello,world");
        assert_eq!(s("Right", &[Value::Int(5)]), "world");
        assert_eq!(s("Find", &[Value::from(","), Value::Int(0)]), "5");
        assert_eq!(s("Find", &[Value::from("o"), Value::Int(5)]), "7");
        assert_eq!(s("MakeUpper", &[]), "HELLO,WORLD");
        assert_eq!(s("Nope", &[]), "");
        assert_eq!(string_method("x", "Left", &[Value::Int(-1)]).unwrap_err(), RuntimeError::LeftLength(-1));
        assert_eq!(string_method("x", "Right", &[Value::Int(-1)]).unwrap_err(), RuntimeError::RightStart);
        let Value::Array(parts) = string_method("a,,b", "Split", &[]).unwrap() else { panic!() };
        assert_eq!(parts.borrow().len(), 3);
    }

    #[test]
    fn array_methods() {
        let list = Rc::new(RefCell::new(vec![Value::Int(1)]));
        array_method(&list, "insertLast", &[Value::from("x")]);
        array_method(&list, "insertAt", &[Value::Int(99), Value::Int(3)]);
        assert_eq!(array_method(&list, "find", &[Value::from("3")]).as_long(), 2);
        array_method(&list, "removeAt", &[Value::Int(0)]);
        array_method(&list, "resize", &[Value::Int(4)]);
        assert_eq!(list.borrow().len(), 4);
        array_method(&list, "removeLast", &[]);
        assert_eq!(array_method(&list, "length", &[]).as_long(), 3);
        assert_eq!(array_method(&list, "find", &[Value::from("zz")]).as_long(), -1);
    }
}
