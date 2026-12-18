//! The techsetdef grammar after preprocessing (C# `TechsetdefSyntax`): a tokenizer and a recursive-descent parser for
//! elements, and the field set an element has once its parents are applied.
//!
//! An element is `Type("name"[, args]) [: "parent"] { key = v, ...; key += v; Nested(...) {...} }`, or a patch
//! `Type("name").key = v` applied to an earlier element. A value is `"string"`, a bareword, a GDT reference
//! `<field[, default]>`, or a constructor call `Type(args) [: "parent"] [{ body }]`.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// What a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueKind {
    String,
    Ident,
    GdtRef,
    Call,
}

/// One value.
#[derive(Clone, Debug)]
pub(crate) struct TsValue {
    pub kind: ValueKind,
    /// String or bareword text, a GDT reference's field, or a call's type.
    pub text: String,
    /// `<field, default>`.
    pub ref_default: Option<Arc<TsValue>>,
    /// A call's arguments.
    pub args: Vec<Arc<TsValue>>,
    /// `Call(...) : "parent"`.
    pub parent: Option<String>,
    /// `Call(...) { body }`.
    pub body: Option<Vec<TsStatement>>,
}

impl TsValue {
    fn new(kind: ValueKind, text: String) -> Self {
        TsValue { kind, text, ref_default: None, args: Vec::new(), parent: None, body: None }
    }

    /// A string or a bareword.
    pub fn is_text(&self) -> bool {
        matches!(self.kind, ValueKind::String | ValueKind::Ident)
    }
}

impl fmt::Display for TsValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            ValueKind::String => write!(f, "\"{}\"", self.text),
            ValueKind::Ident => f.write_str(&self.text),
            ValueKind::GdtRef => match &self.ref_default {
                None => write!(f, "<{}>", self.text),
                Some(d) => write!(f, "<{}, {d}>", self.text),
            },
            ValueKind::Call => {
                let args: Vec<String> = self.args.iter().map(ToString::to_string).collect();
                write!(f, "{}({})", self.text, args.join(", "))?;
                if let Some(p) = &self.parent {
                    write!(f, " : \"{p}\"")?;
                }
                if self.body.is_some() {
                    f.write_str(" {...}")?;
                }
                Ok(())
            }
        }
    }
}

/// `key = v[, v...]`, `key += ...`, or a nested element (`block`).
#[derive(Clone, Debug, Default)]
pub(crate) struct TsStatement {
    pub key: String,
    pub append: bool,
    pub values: Vec<Arc<TsValue>>,
    pub block: Option<TsBlock>,
}

/// A top-level element.
#[derive(Clone, Debug, Default)]
pub(crate) struct TsBlock {
    pub ty: String,
    pub args: Vec<Arc<TsValue>>,
    pub parent: Option<String>,
    pub body: Vec<TsStatement>,
    /// `Type("name").key = value`: a patch to an earlier element.
    pub is_patch: bool,
}

impl TsBlock {
    /// The first argument's text: the element's name.
    pub fn name(&self) -> &str {
        self.args.first().map_or("", |a| a.text.as_str())
    }

    /// Every name it declares: a technique may take several (`Technique( "unlit", "lit" )`), one body for each;
    /// anything else is named by its first argument alone.
    pub fn names(&self) -> Vec<&str> {
        if self.ty == "Technique" || self.ty == "TechniqueTemplate" {
            self.args.iter().map(|a| a.text.as_str()).collect()
        } else {
            vec![self.name()]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Str,
    Ident,
    Punct,
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    text: String,
    line: usize,
}

const PUNCT: &str = "(){},=:<>;";

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '-' | '+' | '/')
}

fn lex(src: &str) -> Vec<Token> {
    let s: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let (mut i, mut line) = (0, 1);
    let tok = |kind, text: String, line| Token { kind, text, line };
    while i < s.len() {
        let c = s[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '/' && s.get(i + 1) == Some(&'/') {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && s.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < s.len() && !(s[i] == '*' && s[i + 1] == '/') {
                if s[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 2;
        } else if c == '"' {
            i += 1;
            let start = i;
            while i < s.len() && s[i] != '"' && s[i] != '\n' {
                i += 1;
            }
            toks.push(tok(TokenKind::Str, s[start..i].iter().collect(), line));
            // Past the closing quote, or past the newline that ended an unterminated string (uncounted, as in the C#).
            i += 1;
        } else if c == '+' && s.get(i + 1) == Some(&'=') {
            toks.push(tok(TokenKind::Punct, "+=".into(), line));
            i += 2;
        } else if PUNCT.contains(c) {
            toks.push(tok(TokenKind::Punct, c.to_string(), line));
            i += 1;
        } else if is_ident_char(c) {
            let start = i;
            while i < s.len() && is_ident_char(s[i]) {
                i += 1;
            }
            toks.push(tok(TokenKind::Ident, s[start..i].iter().collect(), line));
        } else {
            toks.push(tok(TokenKind::Punct, c.to_string(), line));
            i += 1;
        }
    }
    toks.push(tok(TokenKind::Eof, String::new(), line));
    toks
}

/// A parse error: the message the warning carries.
struct ParseError(String);

struct Parser {
    t: Vec<Token>,
    p: usize,
}

type Parsed<T> = Result<T, ParseError>;

impl Parser {
    /// The token at `p`. Reading past the end gives the end token (the C# indexed past it and threw out of the parse,
    /// failing the whole techset: `ap_rnd_fix_techsetdef_parent_at_end`).
    fn at(&self, p: usize) -> &Token {
        &self.t[p.min(self.t.len() - 1)]
    }

    fn cur(&self) -> &Token {
        self.at(self.p)
    }

    fn is(&self, s: &str) -> bool {
        let t = self.cur();
        t.kind == TokenKind::Punct && t.text == s
    }

    fn eof(&self) -> bool {
        self.cur().kind == TokenKind::Eof
    }

    fn take(&mut self) -> Token {
        let t = self.cur().clone();
        self.p += 1;
        t
    }

    fn error<T>(&self, message: String) -> Parsed<T> {
        Err(ParseError(format!("line {}: {message}", self.cur().line)))
    }

    fn expect(&mut self, s: &str) -> Parsed<()> {
        if !self.is(s) {
            return self.error(format!("expected '{s}', got '{}'", self.cur().text));
        }
        self.p += 1;
        Ok(())
    }

    fn block(&mut self) -> Parsed<TsBlock> {
        if self.cur().kind != TokenKind::Ident {
            return self.error(format!("expected an element type, got '{}'", self.cur().text));
        }
        let mut b = TsBlock { ty: self.take().text, ..TsBlock::default() };
        self.expect("(")?;
        b.args = self.arg_list(")")?;
        if self.cur().kind == TokenKind::Ident && self.cur().text.starts_with('.') {
            // Type("name").key = value
            let mut key = self.take().text[1..].to_owned();
            if key.is_empty() && self.cur().kind == TokenKind::Ident {
                key = self.take().text;
            }
            let mut st = TsStatement { key: key.clone(), ..TsStatement::default() };
            if self.is("=") {
                self.p += 1;
            } else if self.is("+=") {
                st.append = true;
                self.p += 1;
            } else {
                return self.error(format!("expected '=' after .{key}"));
            }
            self.values_into(&mut st)?;
            b.is_patch = true;
            b.body.push(st);
            return Ok(b);
        }
        if self.is(":") {
            self.p += 1;
            b.parent = Some(self.take().text);
        }
        self.expect("{")?;
        b.body = self.body()?;
        self.expect("}")?;
        Ok(b)
    }

    fn values_into(&mut self, st: &mut TsStatement) -> Parsed<()> {
        st.values.push(Arc::new(self.value()?));
        while self.is(",") {
            self.p += 1;
            st.values.push(Arc::new(self.value()?));
        }
        Ok(())
    }

    fn arg_list(&mut self, close: &str) -> Parsed<Vec<Arc<TsValue>>> {
        let mut args = Vec::new();
        while !self.is(close) {
            if self.eof() {
                return self.error("unterminated argument list".into());
            }
            args.push(Arc::new(self.value()?));
            if self.is(",") {
                self.p += 1;
            } else if !self.is(close) {
                return self.error(format!("expected ',' or '{close}', got '{}'", self.cur().text));
            }
        }
        self.p += 1;
        Ok(args)
    }

    fn body(&mut self) -> Parsed<Vec<TsStatement>> {
        let mut body = Vec::new();
        while !self.is("}") && !self.eof() {
            if self.is(";") {
                self.p += 1;
                continue;
            }
            if self.cur().kind != TokenKind::Ident {
                return self.error(format!("expected a key, got '{}'", self.cur().text));
            }
            let next = self.at(self.p + 1);
            if next.kind == TokenKind::Punct && next.text == "(" {
                let key = self.cur().text.clone();
                let block = self.block()?;
                body.push(TsStatement { key, block: Some(block), ..TsStatement::default() });
                continue;
            }
            let mut st = TsStatement { key: self.take().text, ..TsStatement::default() };
            if self.is("=") {
                self.p += 1;
            } else if self.is("+=") {
                st.append = true;
                self.p += 1;
            } else {
                return self.error(format!("expected '=' after {}, got '{}'", st.key, self.cur().text));
            }
            self.values_into(&mut st)?;
            body.push(st);
        }
        Ok(body)
    }

    fn value(&mut self) -> Parsed<TsValue> {
        let tk = self.cur().clone();
        match tk.kind {
            TokenKind::Str => {
                self.p += 1;
                Ok(TsValue::new(ValueKind::String, tk.text))
            }
            TokenKind::Punct if tk.text == "<" => {
                self.p += 1;
                let mut field = String::new();
                while !self.eof() && !self.is(",") && !self.is(">") {
                    field.push_str(&self.take().text);
                }
                let mut v = TsValue::new(ValueKind::GdtRef, field);
                if self.is(",") {
                    self.p += 1;
                    v.ref_default = Some(Arc::new(self.value()?));
                }
                self.expect(">")?;
                Ok(v)
            }
            TokenKind::Ident => {
                self.p += 1;
                if !self.is("(") {
                    return Ok(TsValue::new(ValueKind::Ident, tk.text));
                }
                self.p += 1;
                let mut call = TsValue::new(ValueKind::Call, tk.text);
                call.args = self.arg_list(")")?;
                if self.is(":") {
                    self.p += 1;
                    call.parent = Some(self.take().text);
                }
                if self.is("{") {
                    self.p += 1;
                    call.body = Some(self.body()?);
                    self.expect("}")?;
                }
                Ok(call)
            }
            _ => self.error(format!("unexpected '{}'", tk.text)),
        }
    }
}

/// Parses preprocessed techsetdef text. A malformed element is a warning (`<label>: parse error ...`), and parsing
/// resumes past the next balanced top-level `}`.
pub(crate) fn parse(src: &str, label: &str, warnings: &mut Vec<String>) -> Vec<TsBlock> {
    let mut ps = Parser { t: lex(src), p: 0 };
    let mut blocks = Vec::new();
    while !ps.eof() {
        if ps.is(";") {
            ps.p += 1;
            continue;
        }
        let start = ps.p;
        match ps.block() {
            Ok(b) => blocks.push(b),
            Err(ParseError(message)) => {
                warnings.push(format!("{label}: parse error {message}"));
                ps.p = start;
                let mut depth = 0i32;
                while !ps.eof() {
                    if ps.is("{") {
                        depth += 1;
                    } else if ps.is("}") {
                        depth -= 1;
                        if depth <= 0 {
                            ps.p += 1;
                            break;
                        }
                    }
                    ps.p += 1;
                }
            }
        }
    }
    blocks
}

/// An element's fields after inheritance: `: "parent"` copies the parent's fields, then the element's statements
/// apply in order (`=` replaces, `+=` appends). Keys keep their first-declared order.
#[derive(Clone, Debug, Default)]
pub(crate) struct TsFields {
    keys: Vec<String>,
    values: HashMap<String, Vec<Arc<TsValue>>>,
}

impl TsFields {
    pub fn apply(&mut self, statements: &[TsStatement]) {
        for s in statements {
            if s.block.is_some() {
                continue;
            }
            let list = match self.values.get_mut(&s.key) {
                Some(l) => l,
                None => {
                    self.keys.push(s.key.clone());
                    self.values.entry(s.key.clone()).or_default()
                }
            };
            if !s.append {
                list.clear();
            }
            list.extend(s.values.iter().cloned());
        }
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    pub fn has(&self, key: &str) -> bool {
        self.values.get(key).is_some_and(|l| !l.is_empty())
    }

    pub fn all(&self, key: &str) -> &[Arc<TsValue>] {
        self.values.get(key).map_or(&[], Vec::as_slice)
    }

    pub fn first(&self, key: &str) -> Option<&Arc<TsValue>> {
        self.values.get(key).and_then(|l| l.first())
    }

    /// The first value's text, when it is a string or a bareword.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.first(key).filter(|v| v.is_text()).map(|v| v.text.as_str())
    }

    /// Every string or bareword value's text.
    pub fn strings(&self, key: &str) -> Vec<String> {
        self.all(key).iter().filter(|v| v.is_text()).map(|v| v.text.clone()).collect()
    }
}
