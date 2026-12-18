//! A recursive-descent parser for the deffile language. Top level holds only declarations (functions and global
//! variables); statements and expressions follow C precedence. It parses into a caller's [`Program`], so a parse
//! error keeps every declaration read before it, exactly as the C# did.

use std::sync::Arc;

use crate::ast::{AssignOp, BinaryOp, CaseClause, Expr, FuncDecl, Param, Program, Stmt, UnaryOp, VarDecl};
use crate::lex::{LexError, Literal, TokKind, Token, tokenize};

/// Why a file stopped parsing. The messages are the C#'s, since they reach the user in load warnings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error(transparent)]
    Lex(#[from] LexError),
    #[error("Expected '{expected}' but found '{found}' (line {line})")]
    Expected { expected: &'static str, found: String, line: u32 },
    #[error("Unexpected token '{text}' (line {line})")]
    Unexpected { text: String, line: u32 },
    /// The parser read past the end of the tokens (a declaration cut off by the end of the file): the C# indexed
    /// past its token list.
    #[error(
        "Index was out of range. Must be non-negative and less than the size of the collection. (Parameter 'index')"
    )]
    PastEnd,
}

type Result<T> = std::result::Result<T, ParseError>;

const TYPE_STARTERS: [&str; 11] =
    ["void", "int", "float", "double", "bool", "string", "uint", "array", "const", "asset", "entryControl"];

/// Binary operator tiers, lowest precedence first.
const BINARY_TIERS: [&[(&str, BinaryOp)]; 6] = [
    &[("||", BinaryOp::Or)],
    &[("&&", BinaryOp::And)],
    &[("==", BinaryOp::Eq), ("!=", BinaryOp::Ne)],
    &[("<", BinaryOp::Lt), ("<=", BinaryOp::Le), (">", BinaryOp::Gt), (">=", BinaryOp::Ge)],
    &[("+", BinaryOp::Add), ("-", BinaryOp::Sub)],
    &[("*", BinaryOp::Mul), ("/", BinaryOp::Div), ("%", BinaryOp::Rem)],
];

/// Lexes and parses `src` into `prog`.
pub fn parse_source(src: &str, prog: &mut Program) -> Result<()> {
    let tokens = tokenize(src)?;
    parse_into(&tokens, prog)
}

/// Parses `tokens` (ending in Eof) into `prog`.
pub fn parse_into(tokens: &[Token], prog: &mut Program) -> Result<()> {
    Parser { t: tokens, p: 0 }.top_level(prog)
}

struct Parser<'a> {
    t: &'a [Token],
    p: usize,
}

impl<'a> Parser<'a> {
    fn cur(&self) -> Result<&'a Token> {
        self.t.get(self.p).ok_or(ParseError::PastEnd)
    }

    fn next(&self) -> Result<&'a Token> {
        let last = self.t.len().checked_sub(1).ok_or(ParseError::PastEnd)?;
        self.t.get((self.p + 1).min(last)).ok_or(ParseError::PastEnd)
    }

    fn is_eof(&self) -> Result<bool> {
        Ok(self.cur()?.kind == TokKind::Eof)
    }

    fn advance(&mut self) -> Result<&'a Token> {
        let t = self.cur()?;
        self.p += 1;
        Ok(t)
    }

    fn check_op(&self, s: &str) -> Result<bool> {
        let c = self.cur()?;
        Ok(c.kind == TokKind::Op && &*c.text == s)
    }

    fn check_ident(&self, s: &str) -> Result<bool> {
        let c = self.cur()?;
        Ok(c.kind == TokKind::Ident && &*c.text == s)
    }

    fn expect(&mut self, op: &'static str) -> Result<()> {
        if !self.check_op(op)? {
            let c = self.cur()?;
            return Err(ParseError::Expected { expected: op, found: c.text.to_string(), line: c.line });
        }
        self.advance()?;
        Ok(())
    }

    fn accept(&mut self, op: &str) -> Result<bool> {
        if self.check_op(op)? {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn top_level(&mut self, prog: &mut Program) -> Result<()> {
        while !self.is_eof()? {
            let (type_name, is_array) = self.parse_type()?;
            let name = self.advance()?.text.clone();
            if self.check_op("(")? {
                let f = self.function_rest(name)?;
                prog.funcs.insert(f.name.clone(), Arc::new(f));
            } else {
                let mut decl = VarDecl { type_name, is_array, vars: Vec::new() };
                self.declarators_rest(&mut decl, name)?;
                prog.globals.push(Arc::new(decl));
            }
        }
        Ok(())
    }

    fn function_rest(&mut self, name: Arc<str>) -> Result<FuncDecl> {
        let mut params = Vec::new();
        self.expect("(")?;
        if !self.check_op(")")? {
            loop {
                let (type_name, is_array) = self.parse_type()?;
                let by_ref = self.accept("&")?;
                let pname = self.advance()?.text.clone();
                let default = if self.accept("=")? { Some(self.assignment()?) } else { None };
                params.push(Param { type_name, is_array, by_ref, name: pname, default });
                if !self.accept(",")? {
                    break;
                }
            }
        }
        self.expect(")")?;
        let body = self.block()?;
        Ok(FuncDecl { name, params, body })
    }

    /// A type: optional `const`, a name, and for `array` its `<element>` (ignored). Returns the base name.
    fn parse_type(&mut self) -> Result<(Arc<str>, bool)> {
        if self.check_ident("const")? {
            self.advance()?;
        }
        let base = self.advance()?.text.clone();
        let mut is_array = false;
        if &*base == "array" && self.check_op("<")? {
            self.advance()?;
            self.parse_type()?;
            self.expect(">")?;
            is_array = true;
        }
        Ok((base, is_array))
    }

    /// A statement starting with a type name followed by an identifier is a declaration; `int(` is a cast.
    fn looks_like_declaration(&self) -> Result<bool> {
        let c = self.cur()?;
        if c.kind != TokKind::Ident || !TYPE_STARTERS.contains(&&*c.text) {
            return Ok(false);
        }
        if &*c.text == "array" || &*c.text == "const" {
            return Ok(true);
        }
        Ok(self.next()?.kind == TokKind::Ident)
    }

    fn block(&mut self) -> Result<Vec<Stmt>> {
        let mut stmts = Vec::new();
        self.expect("{")?;
        while !self.check_op("}")? && !self.is_eof()? {
            stmts.push(self.statement()?);
        }
        self.expect("}")?;
        Ok(stmts)
    }

    fn statement(&mut self) -> Result<Stmt> {
        if self.check_op("{")? {
            return Ok(Stmt::Block(self.block()?));
        }
        if self.check_op(";")? {
            self.advance()?;
            return Ok(Stmt::Block(Vec::new()));
        }
        if self.check_ident("if")? {
            return self.if_stmt();
        }
        if self.check_ident("for")? {
            return self.for_stmt();
        }
        if self.check_ident("while")? {
            return self.while_stmt();
        }
        if self.check_ident("switch")? {
            return self.switch_stmt();
        }
        if self.check_ident("return")? {
            self.advance()?;
            let value = if self.check_op(";")? { None } else { Some(self.assignment()?) };
            self.accept(";")?;
            return Ok(Stmt::Return(value));
        }
        if self.check_ident("break")? {
            self.advance()?;
            self.accept(";")?;
            return Ok(Stmt::Break);
        }
        if self.check_ident("continue")? {
            self.advance()?;
            self.accept(";")?;
            return Ok(Stmt::Continue);
        }
        if self.looks_like_declaration()? {
            return self.var_decl_statement();
        }
        let e = self.assignment()?;
        self.accept(";")?;
        Ok(Stmt::Expr(e))
    }

    fn var_decl_statement(&mut self) -> Result<Stmt> {
        let (type_name, is_array) = self.parse_type()?;
        let name = self.advance()?.text.clone();
        let mut decl = VarDecl { type_name, is_array, vars: Vec::new() };
        self.declarators_rest(&mut decl, name)?;
        Ok(Stmt::VarDecl(decl))
    }

    fn declarators_rest(&mut self, decl: &mut VarDecl, first: Arc<str>) -> Result<()> {
        let init = if self.accept("=")? { Some(self.initializer()?) } else { None };
        decl.vars.push((first, init));
        while self.accept(",")? {
            let name = self.advance()?.text.clone();
            let init = if self.accept("=")? { Some(self.initializer()?) } else { None };
            decl.vars.push((name, init));
        }
        self.accept(";")?;
        Ok(())
    }

    fn initializer(&mut self) -> Result<Expr> {
        if self.check_op("{")? { self.array_literal() } else { self.assignment() }
    }

    fn array_literal(&mut self) -> Result<Expr> {
        self.expect("{")?;
        let mut elements = Vec::new();
        if !self.check_op("}")? {
            loop {
                if self.check_op("}")? {
                    break; // trailing comma
                }
                elements.push(self.initializer()?);
                if !self.accept(",")? {
                    break;
                }
            }
        }
        self.expect("}")?;
        Ok(Expr::ArrayLit(elements))
    }

    fn if_stmt(&mut self) -> Result<Stmt> {
        self.advance()?;
        self.expect("(")?;
        let cond = self.assignment()?;
        self.expect(")")?;
        let then = Box::new(self.statement()?);
        let els = if self.check_ident("else")? {
            self.advance()?;
            Some(Box::new(self.statement()?))
        } else {
            None
        };
        Ok(Stmt::If { cond, then, els })
    }

    fn for_stmt(&mut self) -> Result<Stmt> {
        self.advance()?;
        self.expect("(")?;
        let init = if self.check_op(";")? {
            self.advance()?;
            None
        } else if self.looks_like_declaration()? {
            Some(Box::new(self.var_decl_statement()?))
        } else {
            let e = self.assignment()?;
            self.accept(";")?;
            Some(Box::new(Stmt::Expr(e)))
        };
        let cond = if self.check_op(";")? { None } else { Some(self.assignment()?) };
        self.expect(";")?;
        let update = if self.check_op(")")? { None } else { Some(self.assignment()?) };
        self.expect(")")?;
        let body = Box::new(self.statement()?);
        Ok(Stmt::For { init, cond, update, body })
    }

    fn while_stmt(&mut self) -> Result<Stmt> {
        self.advance()?;
        self.expect("(")?;
        let cond = self.assignment()?;
        self.expect(")")?;
        let body = Box::new(self.statement()?);
        Ok(Stmt::For { init: None, cond: Some(cond), update: None, body })
    }

    fn switch_stmt(&mut self) -> Result<Stmt> {
        self.advance()?;
        self.expect("(")?;
        let subject = self.assignment()?;
        self.expect(")")?;
        self.expect("{")?;
        let mut cases = Vec::new();
        while !self.check_op("}")? && !self.is_eof()? {
            let mut clause = CaseClause { values: Vec::new(), is_default: false, body: Vec::new() };
            // Consecutive labels share one body.
            while self.check_ident("case")? || self.check_ident("default")? {
                if self.check_ident("default")? {
                    self.advance()?;
                    clause.is_default = true;
                } else {
                    self.advance()?;
                    clause.values.push(self.assignment()?);
                }
                self.expect(":")?;
            }
            while !self.check_ident("case")?
                && !self.check_ident("default")?
                && !self.check_op("}")?
                && !self.is_eof()?
            {
                clause.body.push(self.statement()?);
            }
            cases.push(clause);
        }
        self.expect("}")?;
        Ok(Stmt::Switch { subject, cases })
    }

    fn assignment(&mut self) -> Result<Expr> {
        let left = self.ternary()?;
        let c = self.cur()?;
        if c.kind == TokKind::Op {
            let op = match &*c.text {
                "=" => Some(AssignOp::Set),
                "+=" => Some(AssignOp::Add),
                "-=" => Some(AssignOp::Sub),
                "*=" => Some(AssignOp::Mul),
                "/=" => Some(AssignOp::Div),
                _ => None,
            };
            if let Some(op) = op {
                self.advance()?;
                let value = self.assignment()?;
                return Ok(Expr::Assign { target: Box::new(left), op, value: Box::new(value) });
            }
        }
        Ok(left)
    }

    fn ternary(&mut self) -> Result<Expr> {
        let cond = self.binary(0)?;
        if self.check_op("?")? {
            self.advance()?;
            let then = self.assignment()?;
            self.expect(":")?;
            let els = self.assignment()?;
            return Ok(Expr::Ternary { cond: Box::new(cond), then: Box::new(then), els: Box::new(els) });
        }
        Ok(cond)
    }

    fn binary(&mut self, tier: usize) -> Result<Expr> {
        let Some(ops) = BINARY_TIERS.get(tier) else { return self.unary() };
        let mut left = self.binary(tier + 1)?;
        loop {
            let c = self.cur()?;
            let found = if c.kind == TokKind::Op { ops.iter().find(|(s, _)| *s == &*c.text) } else { None };
            let Some(&(_, op)) = found else { break };
            self.advance()?;
            let right = self.binary(tier + 1)?;
            left = Expr::Binary { op, left: Box::new(left), right: Box::new(right) };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr> {
        let c = self.cur()?;
        if c.kind == TokKind::Op {
            let op = match &*c.text {
                "!" => Some(UnaryOp::Not),
                "-" => Some(UnaryOp::Neg),
                "+" => Some(UnaryOp::Plus),
                "++" => Some(UnaryOp::Inc),
                "--" => Some(UnaryOp::Dec),
                _ => None,
            };
            if let Some(op) = op {
                self.advance()?;
                let operand = self.unary()?;
                return Ok(Expr::Unary { op, operand: Box::new(operand), prefix: true });
            }
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.check_op(".")? {
                self.advance()?;
                let name = self.advance()?.text.clone();
                let member = Expr::Member { target: Box::new(e), name };
                e = if self.check_op("(")? {
                    let args = self.args()?;
                    Expr::Call { callee: Box::new(member), args }
                } else {
                    member
                };
            } else if self.check_op("(")? {
                let args = self.args()?;
                e = Expr::Call { callee: Box::new(e), args };
            } else if self.check_op("[")? {
                self.advance()?;
                let index = self.assignment()?;
                self.expect("]")?;
                e = Expr::Index { target: Box::new(e), index: Box::new(index) };
            } else if self.check_op("++")? || self.check_op("--")? {
                let op = if self.check_op("++")? { UnaryOp::Inc } else { UnaryOp::Dec };
                self.advance()?;
                e = Expr::Unary { op, operand: Box::new(e), prefix: false };
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn args(&mut self) -> Result<Vec<Expr>> {
        self.expect("(")?;
        let mut args = Vec::new();
        if !self.check_op(")")? {
            loop {
                args.push(self.assignment()?);
                if !self.accept(",")? {
                    break;
                }
            }
        }
        self.expect(")")?;
        Ok(args)
    }

    fn primary(&mut self) -> Result<Expr> {
        let t = self.cur()?;
        match t.kind {
            TokKind::Number | TokKind::Bool => {
                self.advance()?;
                Ok(Expr::Literal(t.value.clone().unwrap_or(Literal::Int(0))))
            }
            TokKind::String => {
                // Adjacent string literals concatenate.
                self.advance()?;
                let mut joined = t.text.to_string();
                while self.cur()?.kind == TokKind::String {
                    joined.push_str(&self.advance()?.text);
                }
                Ok(Expr::Literal(Literal::Str(joined.into())))
            }
            TokKind::Ident => {
                self.advance()?;
                Ok(Expr::Ident(t.text.clone()))
            }
            TokKind::Op if &*t.text == "(" => {
                self.advance()?;
                let inner = self.assignment()?;
                self.expect(")")?;
                Ok(inner)
            }
            TokKind::Op if &*t.text == "{" => self.array_literal(),
            _ => Err(ParseError::Unexpected { text: t.text.to_string(), line: t.line }),
        }
    }
}

#[cfg(test)]
#[allow(clippy::panic, reason = "a test fails by panicking on the wrong shape")]
mod tests {
    use super::*;

    fn parse(src: &str) -> Result<Program> {
        let mut p = Program::default();
        parse_source(src, &mut p)?;
        Ok(p)
    }

    fn body_expr(src: &str) -> Expr {
        let p = parse(&format!("void f() {{ {src}; }}")).unwrap();
        match &p.funcs["f"].body[0] {
            Stmt::Expr(e) => e.clone(),
            other => panic!("not an expression: {other:?}"),
        }
    }

    #[test]
    fn precedence_and_associativity() {
        let e = body_expr("a = b || c && d == 1 + 2 * 3");
        let Expr::Assign { value, .. } = e else { panic!() };
        let Expr::Binary { op: BinaryOp::Or, right, .. } = *value else { panic!() };
        let Expr::Binary { op: BinaryOp::And, right, .. } = *right else { panic!() };
        let Expr::Binary { op: BinaryOp::Eq, right, .. } = *right else { panic!() };
        let Expr::Binary { op: BinaryOp::Add, right, .. } = *right else { panic!() };
        assert!(matches!(*right, Expr::Binary { op: BinaryOp::Mul, .. }));
        // Left associative.
        let Expr::Binary { op: BinaryOp::Sub, left, .. } = body_expr("1 - 2 - 3") else { panic!() };
        assert!(matches!(*left, Expr::Binary { op: BinaryOp::Sub, .. }));
    }

    #[test]
    fn declarations_globals_and_functions() {
        let p = parse(
            "const string Name = \"a\" \"b\"; array<string> List = { \"x\", \"y\", }; int a, b = 2;\n\
             void f( asset Asset, const string& p = \"d\" ) { int(x); int y = 1; }",
        )
        .unwrap();
        assert_eq!(p.globals.len(), 3);
        assert_eq!(p.globals[0].vars[0].1, Some(Expr::Literal(Literal::Str("ab".into()))));
        assert!(p.globals[1].is_array);
        assert_eq!(p.globals[2].vars.len(), 2);
        let f = &p.funcs["f"];
        assert!(f.params[1].by_ref);
        assert!(f.params[1].default.is_some());
        assert!(matches!(f.body[0], Stmt::Expr(Expr::Call { .. })));
        assert!(matches!(f.body[1], Stmt::VarDecl(_)));
    }

    #[test]
    fn control_flow_statements() {
        let p = parse(
            "void f() { for (int i = 0; i < 3; i++) { if (i == 1) continue; else break; } while (x) x--; \
             switch (v) { case 1: case 2: a(); break; default: b(); } return; }",
        )
        .unwrap();
        let body = &p.funcs["f"].body;
        assert!(matches!(body[0], Stmt::For { init: Some(_), cond: Some(_), update: Some(_), .. }));
        assert!(matches!(body[1], Stmt::For { init: None, update: None, .. }));
        let Stmt::Switch { cases, .. } = &body[2] else { panic!() };
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].values.len(), 2);
        assert!(cases[1].is_default);
        assert_eq!(body[3], Stmt::Return(None));
    }

    #[test]
    fn errors_keep_what_came_before() {
        let mut p = Program::default();
        let err = parse_source("int a = 1; void f() { x = ; }", &mut p).unwrap_err();
        assert_eq!(err.to_string(), "Unexpected token ';' (line 1)");
        assert_eq!(p.globals.len(), 1);
        assert!(p.funcs.is_empty());
        let err = parse("void f() { a( }").unwrap_err();
        assert_eq!(err.to_string(), "Unexpected token '}' (line 1)");
        let err = parse("void f( { }").unwrap_err();
        assert_eq!(err.to_string(), "Expected ')' but found '' (line 1)");
        // A declaration cut off by the end of the file reads past the tokens.
        assert_eq!(parse("int").unwrap_err(), ParseError::PastEnd);
    }

    #[test]
    fn member_calls_index_and_postfix() {
        let e = body_expr("Asset.AddEntry_Float( \"x\", 1 ).SetTitle( \"X\" )");
        let Expr::Call { callee, args } = e else { panic!() };
        assert_eq!(args.len(), 1);
        assert!(matches!(*callee, Expr::Member { ref name, .. } if &**name == "SetTitle"));
        assert!(matches!(body_expr("a[i]++"), Expr::Unary { op: UnaryOp::Inc, prefix: false, .. }));
        assert!(matches!(body_expr("-x"), Expr::Unary { op: UnaryOp::Neg, prefix: true, .. }));
    }
}
