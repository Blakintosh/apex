//! An extension's `visibleWhen` rule and a record list's `checks` (C# `VisibleWhen`, AP-EXT-06): key references,
//! literals (number, `"string"` or `'string'`, `true`, `false`), `== != < <= > >=`, `&& || !` and parentheses. Nothing
//! else: no functions, no assignment, nothing that runs. A rule that doesn't parse is reported and hides nothing.
//!
//! ```text
//! or      := and ('||' and)*
//! and     := compare ('&&' compare)*
//! compare := unary (('==' | '!=' | '<' | '<=' | '>' | '>=') unary)?
//! unary   := '!' unary | primary
//! primary := number | string | 'true' | 'false' | key | '(' or ')'
//! ```

use ap_gdf::CiSet;
use ap_gdf::ci::eq_ignore_case;

use crate::json::utf16_len;
use crate::text::trim;

/// The longest rule read (UTF-16 units); anything longer is a manifest mistake, not a condition.
pub const MAX_LENGTH: usize = 1000;

const MAX_DEPTH: usize = 32;

/// A parsed rule.
#[derive(Debug, Clone)]
pub struct Rule {
    text: String,
    root: Node,
    keys: CiSet,
}

impl PartialEq for Rule {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Literal(Value),
    Key(String),
    Not(Box<Node>),
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Compare(Op, Box<Node>, Box<Node>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Text(String),
    Bool(bool),
}

/// A number as `double.TryParse(s.Trim(), NumberStyles.Float, InvariantCulture)` reads one.
pub(crate) fn number(s: &str) -> Option<f64> {
    ap_model::validate::parse_number(trim(s))
}

/// How a bare value reads as a condition: numbers are true unless 0; text is true unless empty, `false`, `off` or
/// `no` (GDT switches hold 0/1, weapon-tech's modes on/off).
pub fn truthy(value: &str) -> bool {
    let value = trim(value);
    if let Some(n) = number(value) {
        return n != 0.0;
    }
    !value.is_empty()
        && !eq_ignore_case(value, "false")
        && !eq_ignore_case(value, "off")
        && !eq_ignore_case(value, "no")
}

fn truthy_value(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Text(t) => truthy(t),
    }
}

impl Rule {
    /// The rule, or why it isn't one ("a '(' is never closed (at character 5)").
    pub fn parse(text: &str) -> Result<Rule, String> {
        if utf16_len(text) > MAX_LENGTH {
            return Err(format!("it is longer than {MAX_LENGTH} characters"));
        }
        let tokens = tokenize(text)?;
        let mut p = Parser { tokens, next: 0, keys: CiSet::new() };
        let root = p.expression(0)?;
        p.expect_end()?;
        Ok(Rule { text: text.to_owned(), root, keys: p.keys })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The keys the rule reads, in the order it names them: only an edit to one of these can change its answer.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.keys.keys()
    }

    pub fn reads(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    /// Whether the rule holds; `value_of` gives a key's effective value (`None` reads as empty).
    pub fn evaluate(&self, value_of: &dyn Fn(&str) -> Option<String>) -> bool {
        truthy_value(&eval(&self.root, value_of))
    }
}

fn eval(node: &Node, value_of: &dyn Fn(&str) -> Option<String>) -> Value {
    match node {
        Node::Literal(v) => v.clone(),
        Node::Key(k) => Value::Text(value_of(k).unwrap_or_default()),
        Node::Not(n) => Value::Bool(!truthy_value(&eval(n, value_of))),
        Node::And(l, r) => Value::Bool(truthy_value(&eval(l, value_of)) && truthy_value(&eval(r, value_of))),
        Node::Or(l, r) => Value::Bool(truthy_value(&eval(l, value_of)) || truthy_value(&eval(r, value_of))),
        Node::Compare(op, l, r) => {
            let (l, r) = (eval(l, value_of), eval(r, value_of));
            if matches!(op, Op::Eq | Op::Ne) {
                // true/false compare as switches: wtInspect == true holds for "1" and "on" alike.
                let equal = match (&l, &r) {
                    (Value::Bool(_), _) | (_, Value::Bool(_)) => truthy_value(&l) == truthy_value(&r),
                    (Value::Text(a), Value::Text(b)) => match (number(a), number(b)) {
                        (Some(x), Some(y)) => x == y,
                        _ => eq_ignore_case(a, b),
                    },
                };
                return Value::Bool(if *op == Op::Eq { equal } else { !equal });
            }
            // Ordering needs two numbers; an empty or non-numeric value is never less or greater than anything.
            let (Some(a), Some(b)) = (number(&text_of(&l)), number(&text_of(&r))) else { return Value::Bool(false) };
            Value::Bool(match op {
                Op::Lt => a < b,
                Op::Le => a <= b,
                Op::Gt => a > b,
                _ => a >= b,
            })
        }
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Text(t) => t.clone(),
        Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
    }
}

// ── Tokens ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    String,
    Bool,
    Key,
    Op,
    Open,
    Close,
    End,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    text: String,
    /// UTF-16 offset.
    at: usize,
}

fn error(what: &str, at: usize) -> String {
    format!("{what} (at character {})", at + 1)
}

fn tokenize(s: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = s.chars().collect();
    // UTF-16 offset of each char, as the C# indexed the string.
    let mut offsets = Vec::with_capacity(chars.len() + 1);
    let mut u = 0;
    for c in &chars {
        offsets.push(u);
        u += c.len_utf16();
    }
    offsets.push(u);
    let mut tokens = Vec::new();
    let mut i = 0;
    let token = |kind, text: String, at: usize| Token { kind, text, at };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = offsets[i];
        if c == '"' || c == '\'' {
            // No escapes: a value is matched as the GDT holds it, backslashes and all.
            let Some(end) = chars[i + 1..].iter().position(|&x| x == c).map(|p| p + i + 1) else {
                return Err(error("a string is never closed", start));
            };
            tokens.push(token(Kind::String, chars[i + 1..end].iter().collect(), start));
            i = end + 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        if c.is_ascii_digit() || ((c == '-' || c == '.') && next.is_some_and(|n| n.is_ascii_digit() || n == '.')) {
            let from = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[from..i].iter().collect();
            if number(&text).is_none() {
                return Err(error(&format!("'{text}' isn't a number"), start));
            }
            tokens.push(token(Kind::Number, text, start));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let from = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[from..i].iter().collect();
            let kind = if word == "true" || word == "false" { Kind::Bool } else { Kind::Key };
            tokens.push(token(kind, word, start));
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if matches!(two.as_str(), "==" | "!=" | "<=" | ">=" | "&&" | "||") {
            tokens.push(token(Kind::Op, two, start));
            i += 2;
            continue;
        }
        match c {
            '<' | '>' | '!' => tokens.push(token(Kind::Op, c.to_string(), start)),
            '(' => tokens.push(token(Kind::Open, "(".into(), start)),
            ')' => tokens.push(token(Kind::Close, ")".into(), start)),
            '=' => return Err(error("'=' compares as '=='", start)),
            '&' | '|' => return Err(error(&format!("'{c}' combines as '{c}{c}'"), start)),
            _ => return Err(error(&format!("'{c}' isn't part of a rule"), start)),
        }
        i += 1;
    }
    tokens.push(token(Kind::End, String::new(), u));
    Ok(tokens)
}

// ── Parsing ───────────────────────────────────────────────────────────────
// Precedence as in C: ! binds tightest, then comparisons, then &&, then ||. Comparisons don't chain.

struct Parser {
    tokens: Vec<Token>,
    next: usize,
    keys: CiSet,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.next.min(self.tokens.len() - 1)]
    }

    fn is_op(&self, op: &str) -> bool {
        self.peek().kind == Kind::Op && self.peek().text == op
    }

    fn expect_end(&self) -> Result<(), String> {
        let t = self.peek();
        if t.kind != Kind::End {
            return Err(error(&format!("unexpected '{}'", t.text), t.at));
        }
        Ok(())
    }

    fn expression(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return Err(error("it nests too deeply", self.peek().at));
        }
        let mut left = self.and(depth)?;
        while self.is_op("||") {
            self.next += 1;
            left = Node::Or(Box::new(left), Box::new(self.and(depth)?));
        }
        Ok(left)
    }

    fn and(&mut self, depth: usize) -> Result<Node, String> {
        let mut left = self.comparison(depth)?;
        while self.is_op("&&") {
            self.next += 1;
            left = Node::And(Box::new(left), Box::new(self.comparison(depth)?));
        }
        Ok(left)
    }

    fn comparison(&mut self, depth: usize) -> Result<Node, String> {
        let left = self.unary(depth)?;
        let t = self.peek();
        let op = match (t.kind, t.text.as_str()) {
            (Kind::Op, "==") => Op::Eq,
            (Kind::Op, "!=") => Op::Ne,
            (Kind::Op, "<") => Op::Lt,
            (Kind::Op, "<=") => Op::Le,
            (Kind::Op, ">") => Op::Gt,
            (Kind::Op, ">=") => Op::Ge,
            _ => return Ok(left),
        };
        self.next += 1;
        Ok(Node::Compare(op, Box::new(left), Box::new(self.unary(depth)?)))
    }

    fn unary(&mut self, depth: usize) -> Result<Node, String> {
        if !self.is_op("!") {
            return self.primary(depth);
        }
        if depth > MAX_DEPTH {
            return Err(error("it nests too deeply", self.peek().at));
        }
        self.next += 1;
        Ok(Node::Not(Box::new(self.unary(depth + 1)?)))
    }

    fn primary(&mut self, depth: usize) -> Result<Node, String> {
        let t = self.peek().clone();
        match t.kind {
            Kind::Number | Kind::String => {
                self.next += 1;
                Ok(Node::Literal(Value::Text(t.text)))
            }
            Kind::Bool => {
                self.next += 1;
                Ok(Node::Literal(Value::Bool(t.text == "true")))
            }
            Kind::Key => {
                self.next += 1;
                self.keys.add(&t.text);
                Ok(Node::Key(t.text))
            }
            Kind::Open => {
                self.next += 1;
                let inner = self.expression(depth + 1)?;
                let close = self.peek();
                if close.kind != Kind::Close {
                    let what = if close.kind == Kind::End {
                        "a '(' is never closed".to_owned()
                    } else {
                        format!("expected ')' but found '{}'", close.text)
                    };
                    return Err(error(&what, close.at));
                }
                self.next += 1;
                Ok(inner)
            }
            Kind::End => {
                let what = if self.tokens.len() == 1 { "it is empty" } else { "it ends where a value should be" };
                Err(error(what, t.at))
            }
            _ => Err(error(&format!("expected a value but found '{}'", t.text), t.at)),
        }
    }
}
