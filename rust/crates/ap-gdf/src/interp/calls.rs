//! Calls: casts, script functions (binding arguments, the call-depth limit, memoised pure functions), global host
//! functions, and methods on hosts, strings and arrays.

use std::sync::Arc;

use super::ops::{array_method, string_method};
use super::{Flow, Interpreter, MAX_DEPTH, MAX_OPS, Result, RuntimeError, default_for, memo};
use crate::ast::{Expr, FuncDecl};
use crate::value::Value;

impl Interpreter<'_> {
    fn eval_args(&mut self, args: &[Expr], env: usize) -> Result<Vec<Value>> {
        let mut list = Vec::with_capacity(args.len());
        for a in args {
            list.push(self.eval(a, env)?);
        }
        Ok(list)
    }

    pub(super) fn eval_call(&mut self, callee: &Expr, args: &[Expr], env: usize) -> Result<Value> {
        match callee {
            Expr::Member { target, name } => {
                let t = self.eval(target, env)?;
                let a = self.eval_args(args, env)?;
                self.call_method(&t, name, a)
            }
            Expr::Ident(name) => {
                // Casts evaluate only their first argument.
                let first = |it: &mut Self| -> Result<Option<Value>> {
                    match args.first() {
                        Some(a) => Ok(Some(it.eval(a, env)?)),
                        None => Ok(None),
                    }
                };
                match &**name {
                    "int" | "uint" => return Ok(Value::Int(first(self)?.map_or(0, |v| v.as_long()))),
                    "float" => return Ok(Value::Float(first(self)?.map_or(0.0, |v| v.as_double()))),
                    "string" => return Ok(first(self)?.map_or_else(|| Value::from(""), |v| Value::Str(v.as_str()))),
                    _ => {}
                }
                if let Some(f) = self.prog.func(name).cloned() {
                    let pure = self.purity.is_pure(self.prog, &f);
                    let a = self.eval_args(args, env)?;
                    return if pure { self.call_pure(&f, a) } else { self.call_user(&f, a) };
                }
                if let Some(functions) = self.functions.clone()
                    && !self.quiet
                {
                    self.check_clock(true)?;
                    let a: Vec<Value> = self.eval_args(args, env)?.iter().map(Value::finish).collect();
                    return Ok(functions.invoke(name, &a)?);
                }
                // An unknown global function: ignored, its arguments not evaluated.
                Ok(Value::Null)
            }
            other => {
                self.eval(other, env)?;
                Ok(Value::Null)
            }
        }
    }

    fn call_method(&mut self, target: &Value, method: &str, args: Vec<Value>) -> Result<Value> {
        match target {
            Value::Host(host) => {
                self.check_clock(true)?;
                // Hosts only ever see finished strings, arrays' elements included.
                let args: Vec<Value> = args.iter().map(Value::finish).collect();
                Ok(host.clone().invoke(method, &args)?)
            }
            Value::Str(s) => string_method(s, method, &args),
            Value::Concat(c) => string_method(&c.to_str(), method, &args),
            Value::Array(list) => Ok(array_method(list, method, &args)),
            _ => Ok(Value::Null),
        }
    }

    pub(super) fn call_user(&mut self, f: &Arc<FuncDecl>, args: Vec<Value>) -> Result<Value> {
        self.check_clock(false)?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(RuntimeError::CallDepth);
        }
        self.peak_depth = self.peak_depth.max(self.depth);
        let result = self.call_body(f, args);
        self.depth -= 1;
        result
    }

    fn call_body(&mut self, f: &FuncDecl, args: Vec<Value>) -> Result<Value> {
        let env = self.open_scope(0);
        let mut args = args.into_iter();
        for p in &f.params {
            let v = match args.next() {
                Some(v) => v,
                None => match &p.default {
                    Some(d) => self.eval(d, env)?,
                    None => default_for(&p.type_name, p.is_array),
                },
            };
            self.define(env, &p.name, v);
        }
        let flow = self.exec_block(&f.body, env)?;
        self.close_scope(env);
        if flow == Flow::Return {
            return Ok(std::mem::take(&mut self.return_value));
        }
        Ok(Value::Null)
    }

    /// A pure function called again with equal arguments returns the earlier result, charging what it cost.
    pub(super) fn call_pure(&mut self, f: &Arc<FuncDecl>, args: Vec<Value>) -> Result<Value> {
        let Some(key) = memo::key(&args) else { return self.call_user(f, args) };
        let fkey = Arc::as_ptr(f);
        if let Some(hit) = self.memo.get(&fkey).and_then(|m| m.get(&key)).cloned() {
            self.ops += hit.ops;
            if self.ops > MAX_OPS {
                return Err(RuntimeError::IterationCap);
            }
            if self.depth + hit.depth > MAX_DEPTH {
                return Err(RuntimeError::CallDepth);
            }
            self.peak_depth = self.peak_depth.max(self.depth + hit.depth);
            return Ok(hit.result);
        }
        let (ops, depth, peak) = (self.ops, self.depth, self.peak_depth);
        self.peak_depth = depth;
        let mut result = self.call_user(f, args)?;
        let used = self.peak_depth - depth;
        self.peak_depth = peak.max(self.peak_depth);
        if let Value::Concat(c) = &result {
            result = Value::Str(c.to_str());
        }
        // Only immutable results are shared; an array result belongs to its caller.
        if matches!(result, Value::Null | Value::Str(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_)) {
            let memo = memo::Memo { result: result.clone(), ops: self.ops - ops, depth: used };
            self.memo.entry(fkey).or_default().insert(key, memo);
        }
        Ok(result)
    }
}
