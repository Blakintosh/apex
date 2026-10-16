//! The syntax tree the parser builds and the interpreter walks. Programs are immutable once parsed and shared
//! (`Arc`) between threads: a shared header's functions are parsed once and merged into every deffile that includes
//! it, and the runtime re-runs a type's `GenerateUI` per asset from any thread.

use std::collections::HashMap;
use std::sync::Arc;

use crate::lex::Literal;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnaryOp {
    Not,
    Neg,
    Plus,
    Inc,
    Dec,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// `=` or a compound assignment; the compound ones apply this arithmetic first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Literal),
    Ident(Arc<str>),
    /// `{ a, b, c }`.
    ArrayLit(Vec<Expr>),
    /// `prefix` is false for `x++` / `x--`.
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
        prefix: bool,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
    },
    Assign {
        target: Box<Expr>,
        op: AssignOp,
        value: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Member {
        target: Box<Expr>,
        name: Arc<str>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct VarDecl {
    pub type_name: Arc<str>,
    pub is_array: bool,
    pub vars: Vec<(Arc<str>, Option<Expr>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CaseClause {
    pub values: Vec<Expr>,
    pub is_default: bool,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    /// `{ … }`, which opens a scope (an empty `;` is an empty block).
    Block(Vec<Stmt>),
    VarDecl(VarDecl),
    Expr(Expr),
    If {
        cond: Expr,
        then: Box<Stmt>,
        els: Option<Box<Stmt>>,
    },
    /// `for`, and `while` (a `for` with only a condition).
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    Switch {
        subject: Expr,
        cases: Vec<CaseClause>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub type_name: Arc<str>,
    pub is_array: bool,
    pub by_ref: bool,
    pub name: Arc<str>,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuncDecl {
    pub name: Arc<str>,
    pub params: Vec<Param>,
    /// The body's statements, run in the call's own scope (no extra block scope).
    pub body: Vec<Stmt>,
}

/// A deffile and its includes, merged: one global scope. A later function of the same name replaces an earlier
/// one; globals run in declaration order before any function.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub funcs: HashMap<Arc<str>, Arc<FuncDecl>>,
    pub globals: Vec<Arc<VarDecl>>,
}

impl Program {
    pub fn func(&self, name: &str) -> Option<&Arc<FuncDecl>> {
        self.funcs.get(name)
    }

    /// Adds `other`'s declarations as if it were parsed into this program next.
    pub fn merge(&mut self, other: &Program) {
        for (name, f) in &other.funcs {
            self.funcs.insert(name.clone(), f.clone());
        }
        self.globals.extend(other.globals.iter().cloned());
    }
}
