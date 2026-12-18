//! Memoised calls to pure functions. A call is keyed by its arguments' values (arrays snapshotted, so a later edit
//! to one can't alias the key); a host argument makes the call unmemoisable. A hit still charges the operations and
//! call depth the original call took, so a run's limits trip exactly where they would without the memo.

use std::sync::Arc;

use crate::value::Value;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum MemoValue {
    Null,
    Bool(bool),
    Int(i64),
    /// Bit for bit: -0 and 0 are different arguments (1/x tells them apart), and NaN is itself.
    Float(u64),
    Str(Arc<str>),
    List(Vec<MemoValue>),
}

/// The arguments of one call by value, or `None` when one of them is (or holds) a host object.
pub(super) fn key(args: &[Value]) -> Option<Vec<MemoValue>> {
    args.iter().map(snapshot).collect()
}

fn snapshot(v: &Value) -> Option<MemoValue> {
    Some(match v {
        Value::Null => MemoValue::Null,
        Value::Bool(b) => MemoValue::Bool(*b),
        Value::Int(i) => MemoValue::Int(*i),
        Value::Float(d) => MemoValue::Float(d.to_bits()),
        Value::Str(s) => MemoValue::Str(s.clone()),
        Value::Concat(c) => MemoValue::Str(c.to_str()),
        Value::Array(a) => MemoValue::List(a.borrow().iter().map(snapshot).collect::<Option<Vec<_>>>()?),
        Value::Host(_) => return None,
    })
}

/// An earlier call's result and what it cost.
#[derive(Clone)]
pub(super) struct Memo {
    pub result: Value,
    pub ops: i64,
    pub depth: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn keys_distinguish_types_and_signed_zero() {
        assert_ne!(key(&[Value::Int(1)]), key(&[Value::Float(1.0)]));
        assert_ne!(key(&[Value::Float(0.0)]), key(&[Value::Float(-0.0)]));
        assert_eq!(key(&[Value::Float(f64::NAN)]), key(&[Value::Float(f64::NAN)]));
        assert_ne!(key(&[Value::from("1")]), key(&[Value::Int(1)]));
        let arr = Value::Array(Rc::new(RefCell::new(vec![Value::Int(1)])));
        assert_eq!(key(std::slice::from_ref(&arr)), Some(vec![MemoValue::List(vec![MemoValue::Int(1)])]));
    }
}
