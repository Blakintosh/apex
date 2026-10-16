//! Which script functions are pure: their result depends only on their arguments, and calling them changes nothing
//! a caller can see. Such a call can be answered from an earlier one with equal arguments in the same run (xanim
//! builds the same 60-option notetrack list about 150 times per asset).
//!
//! The test is conservative and static. A pure function reads only its own parameters and locals (never a global,
//! and no local shadows one), assigns only to those locals (never into an array, which may be a caller's), calls
//! only casts, the non-mutating string and array methods and other pure functions, and takes nothing by reference.
//! Host objects reach script only through arguments and globals, so with host-free arguments (checked per call) a
//! pure function cannot touch the asset.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::ast::{Expr, FuncDecl, Program, Stmt};

const READ_ONLY_METHODS: [&str; 11] =
    ["ToInt", "Length", "MakeUpper", "MakeLower", "Left", "Right", "Find", "Split", "IsSpecified", "length", "find"];

/// Remembers each function's verdict for one program. A function being analysed counts as impure, so recursion is
/// never pure.
#[derive(Default)]
pub struct PurityTable {
    known: HashMap<*const FuncDecl, bool>,
}

impl PurityTable {
    pub fn is_pure(&mut self, program: &Program, f: &Arc<FuncDecl>) -> bool {
        let key = Arc::as_ptr(f);
        if let Some(&known) = self.known.get(&key) {
            return known;
        }
        self.known.insert(key, false);
        let pure = Analysis { program, table: self, locals: HashSet::new() }.function(f);
        self.known.insert(key, pure);
        pure
    }
}

struct Analysis<'a> {
    program: &'a Program,
    table: &'a mut PurityTable,
    locals: HashSet<Arc<str>>,
}

impl Analysis<'_> {
    fn function(&mut self, f: &FuncDecl) -> bool {
        for p in &f.params {
            if p.by_ref {
                return false;
            }
            self.locals.insert(p.name.clone());
        }
        for s in &f.body {
            self.collect_locals(s);
        }
        let shadows =
            self.program.globals.iter().flat_map(|g| g.vars.iter()).any(|(name, _)| self.locals.contains(name));
        if shadows {
            return false;
        }
        if f.params.iter().filter_map(|p| p.default.as_ref()).any(|d| !self.expr(d)) {
            return false;
        }
        f.body.iter().all(|s| self.stmt(s))
    }

    fn collect_locals(&mut self, s: &Stmt) {
        match s {
            Stmt::Block(stmts) => stmts.iter().for_each(|x| self.collect_locals(x)),
            Stmt::VarDecl(v) => {
                for (name, _) in &v.vars {
                    self.locals.insert(name.clone());
                }
            }
            Stmt::If { then, els, .. } => {
                self.collect_locals(then);
                if let Some(e) = els {
                    self.collect_locals(e);
                }
            }
            Stmt::For { init, body, .. } => {
                if let Some(i) = init {
                    self.collect_locals(i);
                }
                self.collect_locals(body);
            }
            Stmt::Switch { cases, .. } => {
                for c in cases {
                    c.body.iter().for_each(|x| self.collect_locals(x));
                }
            }
            _ => {}
        }
    }

    fn stmt(&mut self, s: &Stmt) -> bool {
        match s {
            Stmt::Break | Stmt::Continue => true,
            Stmt::Block(stmts) => stmts.iter().all(|x| self.stmt(x)),
            Stmt::VarDecl(v) => v.vars.iter().all(|(_, init)| init.as_ref().is_none_or(|e| self.expr(e))),
            Stmt::Expr(e) => self.expr(e),
            Stmt::If { cond, then, els } => {
                self.expr(cond) && self.stmt(then) && els.as_ref().is_none_or(|e| self.stmt(e))
            }
            Stmt::For { init, cond, update, body } => {
                init.as_ref().is_none_or(|i| self.stmt(i))
                    && cond.as_ref().is_none_or(|c| self.expr(c))
                    && update.as_ref().is_none_or(|u| self.expr(u))
                    && self.stmt(body)
            }
            Stmt::Switch { subject, cases } => {
                self.expr(subject)
                    && cases
                        .iter()
                        .all(|c| c.values.iter().all(|v| self.expr(v)) && c.body.iter().all(|x| self.stmt(x)))
            }
            Stmt::Return(v) => v.as_ref().is_none_or(|e| self.expr(e)),
        }
    }

    fn expr(&mut self, e: &Expr) -> bool {
        match e {
            Expr::Literal(_) => true,
            Expr::Ident(name) => self.locals.contains(name),
            Expr::ArrayLit(items) => items.iter().all(|x| self.expr(x)),
            Expr::Unary { operand, .. } => self.expr(operand),
            Expr::Binary { left, right, .. } => self.expr(left) && self.expr(right),
            Expr::Ternary { cond, then, els } => self.expr(cond) && self.expr(then) && self.expr(els),
            Expr::Assign { target, value, .. } => {
                matches!(**target, Expr::Ident(_)) && self.expr(target) && self.expr(value)
            }
            Expr::Member { target, .. } => self.expr(target),
            Expr::Index { target, index } => self.expr(target) && self.expr(index),
            Expr::Call { callee, args } => {
                if !args.iter().all(|x| self.expr(x)) {
                    return false;
                }
                match &**callee {
                    Expr::Member { target, name } => READ_ONLY_METHODS.contains(&&**name) && self.expr(target),
                    Expr::Ident(name) if matches!(&**name, "int" | "float" | "uint" | "string") => true,
                    Expr::Ident(name) => match self.program.func(name) {
                        Some(callee) => {
                            let callee = callee.clone();
                            self.table.is_pure(self.program, &callee)
                        }
                        None => false,
                    },
                    _ => false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_source;

    fn verdicts(src: &str) -> HashMap<String, bool> {
        let mut p = Program::default();
        parse_source(src, &mut p).unwrap();
        let mut table = PurityTable::default();
        p.funcs.iter().map(|(n, f)| (n.to_string(), table.is_pure(&p, f))).collect()
    }

    #[test]
    fn pure_and_impure_functions() {
        let v = verdicts(
            "int G = 1;\n\
             string Build( int n ) { string s = \"\"; for ( int i = 0; i < n; i++ ) s += i + \"|\"; return s.Left( 3 ); }\n\
             int ReadsGlobal() { return G; }\n\
             int Shadows( int G ) { return G; }\n\
             void ByRef( int& x ) { }\n\
             void Host( asset A ) { A.AddEntry_Float( \"x\", 1 ); }\n\
             int Calls( int n ) { return Build( n ).Length(); }\n\
             int CallsImpure() { return ReadsGlobal(); }\n\
             void IntoArray( array<int> a ) { a[0] = 1; }\n\
             int Rec( int n ) { return Rec( n - 1 ); }\n\
             int Undeclared() { x = 1; return 0; }",
        );
        assert!(v["Build"]);
        assert!(!v["ReadsGlobal"]);
        assert!(!v["Shadows"]);
        assert!(!v["ByRef"]);
        assert!(!v["Host"]);
        assert!(v["Calls"]);
        assert!(!v["CallsImpure"]);
        assert!(!v["IntoArray"]);
        assert!(!v["Rec"]);
        assert!(!v["Undeclared"]);
    }
}
