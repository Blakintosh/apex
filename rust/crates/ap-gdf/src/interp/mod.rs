//! The tree-walking interpreter (C# `GdfInterpreter`). It runs a deffile's `GenerateUI` against a recording host to
//! learn the asset type's entries, and a button's callback against the asset it was clicked on. A run is bounded:
//! two million loop steps, call depth 96, and for a button an optional clock. Control flow (`return`, `break`,
//! `continue`) is a [`Flow`] result, not an error, because deffiles return thousands of times per load.

mod calls;
mod memo;
mod ops;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast::{AssignOp, BinaryOp, Expr, FuncDecl, Program, Stmt, UnaryOp, VarDecl};
use crate::ci::eq_ignore_case;
use crate::purity::PurityTable;
use crate::text::utf16_len;
use crate::value::{Concat, Host, HostError, Value, check_length};

use self::memo::{Memo, MemoValue};
use self::ops::{are_equal, arith, as_int};

/// Loop steps a run may take before it stops.
pub const MAX_OPS: i64 = 2_000_000;
/// How deep script calls may nest.
pub const MAX_DEPTH: i32 = 96;

/// Why a run stopped. The messages are the C#'s: they reach the user in load warnings and button alerts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeError {
    #[error("iteration cap exceeded")]
    IterationCap,
    #[error("max call depth exceeded")]
    CallDepth,
    #[error("the script ran past its time limit")]
    TimeLimit,
    #[error("no {0} function")]
    NoFunction(String),
    #[error("the script built a string over 16M characters")]
    StringTooLong,
    /// `i64::MIN / -1` (or `%`), which .NET throws on.
    #[error("Arithmetic operation resulted in an overflow.")]
    Overflow,
    /// `Left` with a negative count (`Substring`'s exception, as .NET 10 words it).
    #[error("length ('{0}') must be a non-negative value. (Parameter 'length')\r\nActual value was {0}.")]
    LeftLength(i64),
    /// `Right` with a negative count.
    #[error("startIndex cannot be larger than length of string. (Parameter 'startIndex')")]
    RightStart,
    #[error("{0}")]
    Host(String),
}

impl From<HostError> for RuntimeError {
    fn from(e: HostError) -> Self {
        RuntimeError::Host(e.0)
    }
}

type Result<T> = std::result::Result<T, RuntimeError>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Normal,
    Break,
    Continue,
    Return,
}

/// One scope. Function scopes hang off the global scope (index 0), block scopes off the scope they open in.
struct Frame {
    vars: HashMap<Arc<str>, Value>,
    parent: Option<usize>,
}

/// Runs `entry` (normally `GenerateUI`) with `host` as its first parameter. Never fails: a runtime error keeps
/// whatever the host recorded so far and is reported once through `warn` as "runtime error in {entry}: …".
pub fn run(program: &Program, entry: &str, host: Rc<dyn Host>, warn: &mut dyn FnMut(&str)) {
    let mut it = Interpreter::new(program, None, None);
    if let Err(e) = it.execute(entry, host) {
        warn(&format!("runtime error in {entry}: {e}"));
    }
}

/// Calls one script function (a deffile button's callback) with `host` and then `args` as its arguments, after the
/// globals are set up, global host calls (`MessageBox`…) answered by `functions`. When `generated` is given,
/// `GenerateUI` first runs against it, quietly, because APE's script module keeps its globals between calls and
/// callbacks read what it left. `overdue` is polled on loop steps and calls; when it says so the run stops. Returns
/// `None`, or why the run stopped.
pub fn call(
    program: &Program,
    function: &str,
    host: Rc<dyn Host>,
    functions: Rc<dyn Host>,
    generated: Option<Rc<dyn Host>>,
    overdue: Option<&dyn Fn() -> bool>,
    args: Vec<Value>,
) -> Option<String> {
    let mut it = Interpreter::new(program, Some(functions), overdue);
    it.call_entry(function, host, generated, args).err().map(|e| e.to_string())
}

struct Interpreter<'a> {
    prog: &'a Program,
    /// Global host functions; they answer only in a button's run, and not while GenerateUI runs ahead of it.
    functions: Option<Rc<dyn Host>>,
    quiet: bool,
    overdue: Option<&'a dyn Fn() -> bool>,
    calls: u32,
    frames: Vec<Frame>,
    active: usize,
    ops: i64,
    depth: i32,
    peak_depth: i32,
    return_value: Value,
    purity: PurityTable,
    memo: HashMap<*const FuncDecl, HashMap<Vec<MemoValue>, Memo>>,
}

impl<'a> Interpreter<'a> {
    fn new(prog: &'a Program, functions: Option<Rc<dyn Host>>, overdue: Option<&'a dyn Fn() -> bool>) -> Self {
        Interpreter {
            prog,
            functions,
            quiet: false,
            overdue,
            calls: 0,
            frames: vec![Frame { vars: HashMap::new(), parent: None }],
            active: 1,
            ops: 0,
            depth: 0,
            peak_depth: 0,
            return_value: Value::Null,
            purity: PurityTable::default(),
            memo: HashMap::new(),
        }
    }

    fn init_globals(&mut self) -> Result<()> {
        for g in &self.prog.globals {
            self.exec_var_decl(g, 0)?;
        }
        Ok(())
    }

    fn execute(&mut self, entry: &str, host: Rc<dyn Host>) -> Result<()> {
        self.init_globals()?;
        let f = self.prog.func(entry).cloned().ok_or_else(|| RuntimeError::NoFunction(entry.to_owned()))?;
        let env = self.open_scope(0);
        if let Some(p) = f.params.first() {
            self.define(env, &p.name, Value::Host(host));
        }
        self.exec_block(&f.body, env)?;
        Ok(())
    }

    fn call_entry(
        &mut self,
        function: &str,
        host: Rc<dyn Host>,
        generated: Option<Rc<dyn Host>>,
        args: Vec<Value>,
    ) -> Result<()> {
        self.init_globals()?;
        let f = self.prog.func(function).cloned().ok_or_else(|| RuntimeError::NoFunction(function.to_owned()))?;
        if let Some(generated) = generated
            && let Some(generate) = self.prog.func("GenerateUI").cloned()
        {
            self.quiet = true;
            // Whatever it set up before it stopped is what the callback gets, as in APE.
            let _ = self.call_user(&generate, vec![Value::Host(generated)]);
            self.quiet = false;
            self.ops = 0;
            self.depth = 0;
            self.active = 1;
        }
        let mut list = vec![Value::Host(host)];
        list.extend(args);
        self.call_user(&f, list)?;
        Ok(())
    }

    // ── Scopes ──────────────────────────────────────────────────────────────────────────────────────────────────

    fn open_scope(&mut self, parent: usize) -> usize {
        if self.active < self.frames.len() {
            let f = &mut self.frames[self.active];
            f.vars.clear();
            f.parent = Some(parent);
        } else {
            self.frames.push(Frame { vars: HashMap::new(), parent: Some(parent) });
        }
        self.active += 1;
        self.active - 1
    }

    fn close_scope(&mut self, scope: usize) {
        self.frames[scope].vars.clear();
        self.active = scope;
    }

    fn define(&mut self, env: usize, name: &Arc<str>, value: Value) {
        self.frames[env].vars.insert(name.clone(), value);
    }

    fn lookup(&self, env: usize, name: &str) -> Value {
        let mut e = Some(env);
        while let Some(i) = e {
            if let Some(v) = self.frames[i].vars.get(name) {
                return v.clone();
            }
            e = self.frames[i].parent;
        }
        Value::Null
    }

    fn assign(&mut self, env: usize, name: &str, value: Value) -> std::result::Result<(), Value> {
        let mut e = Some(env);
        while let Some(i) = e {
            if let Some(slot) = self.frames[i].vars.get_mut(name) {
                *slot = value;
                return Ok(());
            }
            e = self.frames[i].parent;
        }
        Err(value)
    }

    // ── Limits ──────────────────────────────────────────────────────────────────────────────────────────────────

    fn tick(&mut self) -> Result<()> {
        self.ops += 1;
        if self.ops > MAX_OPS {
            return Err(RuntimeError::IterationCap);
        }
        if self.ops & 255 == 0 && self.overdue.is_some_and(|f| f()) {
            return Err(RuntimeError::TimeLimit);
        }
        Ok(())
    }

    /// A button's run checks its clock on calls too: recursion without a loop never ticks.
    fn check_clock(&mut self, always: bool) -> Result<()> {
        if let Some(overdue) = self.overdue {
            let due = always || {
                self.calls = self.calls.wrapping_add(1);
                self.calls & 63 == 0
            };
            if due && overdue() {
                return Err(RuntimeError::TimeLimit);
            }
        }
        Ok(())
    }

    // ── Statements ──────────────────────────────────────────────────────────────────────────────────────────────

    fn exec_block(&mut self, stmts: &[Stmt], env: usize) -> Result<Flow> {
        for s in stmts {
            let flow = self.exec_stmt(s, env)?;
            if flow != Flow::Normal {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_stmt(&mut self, s: &Stmt, env: usize) -> Result<Flow> {
        match s {
            Stmt::Block(stmts) => {
                let scope = self.open_scope(env);
                let flow = self.exec_block(stmts, scope)?;
                self.close_scope(scope);
                Ok(flow)
            }
            Stmt::VarDecl(v) => {
                self.exec_var_decl(v, env)?;
                Ok(Flow::Normal)
            }
            Stmt::Expr(e) => {
                self.eval(e, env)?;
                Ok(Flow::Normal)
            }
            Stmt::If { cond, then, els } => {
                if self.eval(cond, env)?.as_bool() {
                    return self.exec_stmt(then, env);
                }
                match els {
                    Some(e) => self.exec_stmt(e, env),
                    None => Ok(Flow::Normal),
                }
            }
            Stmt::For { init, cond, update, body } => {
                self.exec_for(init.as_deref(), cond.as_ref(), update.as_ref(), body, env)
            }
            Stmt::Switch { subject, cases } => {
                let subject = self.eval(subject, env)?;
                let mut start = None;
                let mut default = None;
                'find: for (i, c) in cases.iter().enumerate() {
                    if c.is_default {
                        default = Some(i);
                    }
                    for v in &c.values {
                        let v = self.eval(v, env)?;
                        if are_equal(&subject, &v) {
                            start = Some(i);
                            break 'find;
                        }
                    }
                }
                let Some(start) = start.or(default) else { return Ok(Flow::Normal) };
                for case in &cases[start..] {
                    for st in &case.body {
                        match self.exec_stmt(st, env)? {
                            Flow::Normal => {}
                            Flow::Break => return Ok(Flow::Normal),
                            other => return Ok(other),
                        }
                    }
                }
                Ok(Flow::Normal)
            }
            Stmt::Return(v) => {
                self.return_value = match v {
                    Some(e) => self.eval(e, env)?,
                    None => Value::Null,
                };
                Ok(Flow::Return)
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
        }
    }

    fn exec_for(
        &mut self,
        init: Option<&Stmt>,
        cond: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
        env: usize,
    ) -> Result<Flow> {
        let loop_env = self.open_scope(env);
        if let Some(init) = init {
            self.exec_stmt(init, loop_env)?;
        }
        let mut result = Flow::Normal;
        loop {
            if let Some(c) = cond
                && !self.eval(c, loop_env)?.as_bool()
            {
                break;
            }
            self.tick()?;
            // A block body opens its own scope; anything else gets a fresh one per iteration.
            let flow = if matches!(body, Stmt::Block(_)) {
                self.exec_stmt(body, loop_env)?
            } else {
                let iteration = self.open_scope(loop_env);
                let flow = self.exec_stmt(body, iteration)?;
                self.close_scope(iteration);
                flow
            };
            match flow {
                Flow::Break => break,
                Flow::Return => {
                    result = Flow::Return;
                    break;
                }
                _ => {}
            }
            if let Some(u) = update {
                self.eval(u, loop_env)?;
            }
        }
        self.close_scope(loop_env);
        Ok(result)
    }

    fn exec_var_decl(&mut self, v: &VarDecl, env: usize) -> Result<()> {
        for (name, init) in &v.vars {
            let mut value = match init {
                Some(e) => self.eval(e, env)?,
                None => default_for(&v.type_name, v.is_array),
            };
            // AngelScript converts on declaration: `string Digit = i;` holds "7", not 7 (material.awi's
            // "cg" + Digit keys keep their leading zero this way).
            if &*v.type_name == "string" && !v.is_array && !matches!(value, Value::Null | Value::Str(_)) {
                value = Value::Str(value.as_str());
            }
            self.define(env, name, value);
        }
        Ok(())
    }

    // ── Expressions ─────────────────────────────────────────────────────────────────────────────────────────────

    fn eval(&mut self, e: &Expr, env: usize) -> Result<Value> {
        match e {
            Expr::Literal(l) => Ok(Value::from(l)),
            Expr::Ident(name) => Ok(self.lookup(env, name)),
            Expr::ArrayLit(items) => {
                let mut list = Vec::with_capacity(items.len());
                for x in items {
                    list.push(self.eval(x, env)?);
                }
                Ok(Value::Array(Rc::new(RefCell::new(list))))
            }
            Expr::Unary { op, operand, prefix } => self.eval_unary(*op, operand, *prefix, env),
            Expr::Binary { op, left, right } => self.eval_binary(*op, left, right, env),
            Expr::Ternary { cond, then, els } => {
                if self.eval(cond, env)?.as_bool() {
                    self.eval(then, env)
                } else {
                    self.eval(els, env)
                }
            }
            Expr::Assign { target, op, value } => self.eval_assign(target, *op, value, env),
            Expr::Index { target, index } => {
                let t = self.eval(target, env)?;
                let i = as_int(&self.eval(index, env)?);
                Ok(match t {
                    Value::Array(list) if i >= 0 => list.borrow().get(i as usize).cloned().unwrap_or_default(),
                    _ => Value::Null,
                })
            }
            Expr::Member { target, name } => {
                // An array's `.length` read as a property (no parentheses).
                Ok(match self.eval(target, env)? {
                    Value::Array(list) if eq_ignore_case(name, "length") => Value::Int(list.borrow().len() as i64),
                    _ => Value::Null,
                })
            }
            Expr::Call { callee, args } => self.eval_call(callee, args, env),
        }
    }

    fn eval_unary(&mut self, op: UnaryOp, operand: &Expr, prefix: bool, env: usize) -> Result<Value> {
        match op {
            UnaryOp::Not => Ok(Value::Bool(!self.eval(operand, env)?.as_bool())),
            UnaryOp::Neg => Ok(match self.eval(operand, env)? {
                Value::Float(d) => Value::Float(-d),
                v => Value::Int(v.as_long().wrapping_neg()),
            }),
            UnaryOp::Plus => self.eval(operand, env),
            UnaryOp::Inc | UnaryOp::Dec => {
                // Only a variable steps; anything else (`a[i]++`) is not even evaluated.
                let Expr::Ident(name) = operand else { return Ok(Value::Null) };
                let cur = self.lookup(env, name).as_long();
                let next = if op == UnaryOp::Inc { cur.wrapping_add(1) } else { cur.wrapping_sub(1) };
                let _ = self.assign(env, name, Value::Int(next));
                Ok(Value::Int(if prefix { next } else { cur }))
            }
        }
    }

    fn eval_binary(&mut self, op: BinaryOp, left: &Expr, right: &Expr, env: usize) -> Result<Value> {
        match op {
            BinaryOp::And => {
                return Ok(Value::Bool(self.eval(left, env)?.as_bool() && self.eval(right, env)?.as_bool()));
            }
            BinaryOp::Or => {
                return Ok(Value::Bool(self.eval(left, env)?.as_bool() || self.eval(right, env)?.as_bool()));
            }
            _ => {}
        }
        let l = self.eval(left, env)?;
        let r = self.eval(right, env)?;
        match op {
            BinaryOp::Add => {
                if matches!(l, Value::Concat(_)) {
                    return Concat::append(&l, &r.as_str());
                }
                if l.is_string() || r.is_string() {
                    let (ls, rs) = (l.as_str(), r.as_str());
                    check_length(utf16_len(&ls) + utf16_len(&rs))?;
                    let mut joined = String::with_capacity(ls.len() + rs.len());
                    joined.push_str(&ls);
                    joined.push_str(&rs);
                    return Ok(Value::from(joined));
                }
                arith(&l, &r, op)
            }
            BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => arith(&l, &r, op),
            BinaryOp::Eq => Ok(Value::Bool(are_equal(&l, &r))),
            BinaryOp::Ne => Ok(Value::Bool(!are_equal(&l, &r))),
            BinaryOp::Lt => Ok(Value::Bool(l.as_double() < r.as_double())),
            BinaryOp::Le => Ok(Value::Bool(l.as_double() <= r.as_double())),
            BinaryOp::Gt => Ok(Value::Bool(l.as_double() > r.as_double())),
            BinaryOp::Ge => Ok(Value::Bool(l.as_double() >= r.as_double())),
            BinaryOp::And | BinaryOp::Or => Ok(Value::Null),
        }
    }

    fn eval_assign(&mut self, target: &Expr, op: AssignOp, value: &Expr, env: usize) -> Result<Value> {
        let mut rhs = self.eval(value, env)?;
        if op != AssignOp::Set {
            let cur = self.eval(target, env)?;
            rhs = if op == AssignOp::Add && (cur.is_string() || rhs.is_string()) {
                Concat::append(&cur, &rhs.as_str())?
            } else {
                let bin = match op {
                    AssignOp::Add => BinaryOp::Add,
                    AssignOp::Sub => BinaryOp::Sub,
                    AssignOp::Mul => BinaryOp::Mul,
                    AssignOp::Div | AssignOp::Set => BinaryOp::Div,
                };
                arith(&cur, &rhs, bin)?
            };
        }
        match target {
            Expr::Ident(name) => {
                if let Err(v) = self.assign(env, name, rhs.clone()) {
                    self.define(env, name, v);
                }
            }
            Expr::Index { target, index } => {
                // The target and index are evaluated again (a compound assignment evaluated them once already).
                if let Value::Array(list) = self.eval(target, env)? {
                    let i = as_int(&self.eval(index, env)?);
                    let mut l = list.borrow_mut();
                    if i >= 0 && (i as usize) < l.len() {
                        l[i as usize] = rhs.clone();
                    }
                }
            }
            _ => {}
        }
        Ok(rhs)
    }
}

/// A declared variable or parameter's value before anything is assigned.
fn default_for(type_name: &str, is_array: bool) -> Value {
    if is_array {
        return Value::Array(Rc::default());
    }
    match type_name {
        "int" | "uint" => Value::Int(0),
        "float" | "double" => Value::Float(0.0),
        "bool" => Value::Bool(false),
        "string" => Value::from(""),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests;
