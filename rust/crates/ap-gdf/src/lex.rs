//! The lexer for the AngelScript subset BO3 deffiles are written in (`.awi` and the `.h` files they include). It
//! drops comments and preprocessor lines (the loader resolves `#include` separately), reads `"""` heredocs, plain
//! strings with C escapes, numbers with an `f` suffix, and the operators the parser knows. Anything else is
//! skipped one character at a time, as the C# does, so an odd byte never stops a deffile from loading.

use std::sync::Arc;

use crate::num::{Style, parse_double};

/// What a token is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokKind {
    Ident,
    Number,
    String,
    Bool,
    Op,
    Eof,
}

/// A constant value in the source: a number, string or bool literal.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Int(i64),
    Float(f64),
    Str(Arc<str>),
    Bool(bool),
}

/// One token: its kind, its text (the identifier, operator or the number as written; a string's content), its
/// value for literals, and the line it starts on.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokKind,
    pub text: Arc<str>,
    pub value: Option<Literal>,
    pub line: u32,
}

/// A number the lexer could not read (`1e` with no exponent digits): .NET's `double.Parse` throws, and the file's
/// parse stops there.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("The input string '{text}' was not in a correct format.")]
pub struct LexError {
    pub text: String,
    pub line: u32,
}

const MULTI_CHAR_OPS: [&str; 12] = ["+=", "-=", "*=", "/=", "==", "!=", "<=", ">=", "&&", "||", "++", "--"];
const SINGLE_CHAR_OPS: &str = "+-*/%=<>!?:.,;(){}[]&|";

/// Splits `src` into tokens, ending with one [`TokKind::Eof`].
pub fn tokenize(src: &str) -> Result<Vec<Token>, LexError> {
    let mut lx = Lexer { s: src.chars().collect(), i: 0, line: 1, toks: Vec::new() };
    while lx.i < lx.s.len() {
        let c = lx.s[lx.i];
        if c == '\n' {
            lx.line += 1;
            lx.i += 1;
        } else if c.is_whitespace() {
            lx.i += 1;
        } else if lx.skip_comment(c) {
            continue;
        } else if c == '"' {
            lx.string();
        } else if c.is_ascii_digit() || (c == '.' && lx.s.get(lx.i + 1).is_some_and(char::is_ascii_digit)) {
            lx.number()?;
        } else if c.is_alphabetic() || c == '_' {
            lx.ident();
        } else {
            lx.op(c);
        }
    }
    let line = lx.line;
    lx.toks.push(Token { kind: TokKind::Eof, text: "".into(), value: None, line });
    Ok(lx.toks)
}

struct Lexer {
    s: Vec<char>,
    i: usize,
    line: u32,
    toks: Vec<Token>,
}

impl Lexer {
    fn text(&self, from: usize, to: usize) -> String {
        self.s[from..to].iter().collect()
    }

    fn push(&mut self, kind: TokKind, text: Arc<str>, value: Option<Literal>, line: u32) {
        self.toks.push(Token { kind, text, value, line });
    }

    /// Skips a preprocessor line (`#include …`), a `//` comment or a `/* */` comment starting at `c`.
    fn skip_comment(&mut self, c: char) -> bool {
        let n = self.s.len();
        if c == '#' || (c == '/' && self.s.get(self.i + 1) == Some(&'/')) {
            while self.i < n && self.s[self.i] != '\n' {
                self.i += 1;
            }
            return true;
        }
        if c == '/' && self.s.get(self.i + 1) == Some(&'*') {
            self.i += 2;
            while self.i + 1 < n && !(self.s[self.i] == '*' && self.s[self.i + 1] == '/') {
                if self.s[self.i] == '\n' {
                    self.line += 1;
                }
                self.i += 1;
            }
            self.i += 2;
            return true;
        }
        false
    }

    /// A `"""heredoc"""` or a plain string with C escapes.
    fn string(&mut self) {
        let n = self.s.len();
        let start_line = self.line;
        // A heredoc, tested before a plain string. Unterminated, it runs to two characters short of the end (the
        // C# loop's bound), which drops the file's last two characters.
        if self.i + 2 < n && self.s[self.i + 1] == '"' && self.s[self.i + 2] == '"' {
            self.i += 3;
            let start = self.i;
            while self.i + 2 < n && !(self.s[self.i] == '"' && self.s[self.i + 1] == '"' && self.s[self.i + 2] == '"') {
                if self.s[self.i] == '\n' {
                    self.line += 1;
                }
                self.i += 1;
            }
            let text: Arc<str> = self.text(start, self.i.max(start)).into();
            self.i += 3;
            self.push(TokKind::String, text.clone(), Some(Literal::Str(text)), start_line);
            return;
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < n && self.s[self.i] != '"' {
            let ch = self.s[self.i];
            if ch == '\\' && self.i + 1 < n {
                // An escaped newline is kept but not counted as a line, as in the C#.
                out.push(match self.s[self.i + 1] {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    e => e,
                });
                self.i += 2;
                continue;
            }
            if ch == '\n' {
                self.line += 1;
            }
            out.push(ch);
            self.i += 1;
        }
        self.i += 1;
        let text: Arc<str> = out.into();
        self.push(TokKind::String, text.clone(), Some(Literal::Str(text)), start_line);
    }

    /// Digits, an optional fraction and exponent, and an optional `f`. Integers that don't fit 64 bits read as
    /// floats.
    fn number(&mut self) -> Result<(), LexError> {
        let n = self.s.len();
        let start = self.i;
        let mut is_float = false;
        let digits = |lx: &mut Self| {
            while lx.i < n && lx.s[lx.i].is_ascii_digit() {
                lx.i += 1;
            }
        };
        digits(self);
        if self.i < n && self.s[self.i] == '.' {
            is_float = true;
            self.i += 1;
            digits(self);
        }
        if self.i < n && (self.s[self.i] == 'e' || self.s[self.i] == 'E') {
            is_float = true;
            self.i += 1;
            if self.i < n && (self.s[self.i] == '+' || self.s[self.i] == '-') {
                self.i += 1;
            }
            digits(self);
        }
        let num_text = self.text(start, self.i);
        if self.i < n && (self.s[self.i] == 'f' || self.s[self.i] == 'F') {
            is_float = true;
            self.i += 1;
        }
        let line = self.line;
        let as_float =
            || parse_double(&num_text, Style::FloatThousands).ok_or_else(|| LexError { text: num_text.clone(), line });
        let value = match num_text.parse::<i64>() {
            Ok(l) if !is_float => Literal::Int(l),
            _ => Literal::Float(as_float()?),
        };
        self.push(TokKind::Number, num_text.as_str().into(), Some(value), line);
        Ok(())
    }

    fn ident(&mut self) {
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_alphanumeric() || self.s[self.i] == '_') {
            self.i += 1;
        }
        let id = self.text(start, self.i);
        let (kind, value) = match id.as_str() {
            "true" => (TokKind::Bool, Some(Literal::Bool(true))),
            "false" => (TokKind::Bool, Some(Literal::Bool(false))),
            _ => (TokKind::Ident, None),
        };
        let line = self.line;
        self.push(kind, id.into(), value, line);
    }

    /// An operator, or an unknown character (skipped).
    fn op(&mut self, c: char) {
        let line = self.line;
        if let Some(&next) = self.s.get(self.i + 1)
            && let Some(op) = MULTI_CHAR_OPS.iter().find(|op| op.starts_with(c) && op.ends_with(next))
        {
            self.push(TokKind::Op, (*op).into(), None, line);
            self.i += 2;
            return;
        }
        if SINGLE_CHAR_OPS.contains(c) {
            self.push(TokKind::Op, c.to_string().into(), None, line);
        }
        self.i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(TokKind, String)> {
        tokenize(src).unwrap().into_iter().map(|t| (t.kind, t.text.to_string())).collect()
    }

    #[test]
    fn comments_and_directives_are_dropped() {
        let toks = kinds("#include \"x.h\"\n// line\n/* block\n */ a /* */ b");
        assert_eq!(toks, [(TokKind::Ident, "a".into()), (TokKind::Ident, "b".into()), (TokKind::Eof, "".into())]);
    }

    #[test]
    fn numbers_with_suffixes_and_exponents() {
        let toks = tokenize("1 2.5 .5 1e3 3f 1.0f 99999999999999999999").unwrap();
        let vals: Vec<_> = toks.iter().filter_map(|t| t.value.clone()).collect();
        assert_eq!(
            vals,
            [
                Literal::Int(1),
                Literal::Float(2.5),
                Literal::Float(0.5),
                Literal::Float(1000.0),
                Literal::Float(3.0),
                Literal::Float(1.0),
                Literal::Float(1e20),
            ]
        );
        assert_eq!(toks[4].text.as_ref(), "3");
    }

    #[test]
    fn exponent_without_digits_fails_like_double_parse() {
        let err = tokenize("x = 1e;").unwrap_err();
        assert_eq!(err.to_string(), "The input string '1e' was not in a correct format.");
    }

    #[test]
    fn strings_heredocs_and_escapes() {
        let toks = tokenize("\"a\\tb\\q\" \"\"\"raw\n\"text\"\"\"\" x").unwrap();
        assert_eq!(toks[0].text.as_ref(), "a\tbq");
        assert_eq!(toks[1].text.as_ref(), "raw\n\"text");
        assert_eq!(toks[1].line, 1);
        assert_eq!(toks[2].kind, TokKind::String);
        assert_eq!(toks[2].text.as_ref(), " x");
    }

    #[test]
    fn unterminated_heredoc_loses_the_last_two_characters() {
        let toks = tokenize("\"\"\"abcdef").unwrap();
        assert_eq!(toks[0].text.as_ref(), "abcd");
    }

    #[test]
    fn operators_bools_and_lines() {
        let toks = tokenize("a += !true\n&& b-- >= c ? d : e @ f").unwrap();
        let texts: Vec<_> = toks.iter().map(|t| t.text.to_string()).collect();
        assert_eq!(texts, ["a", "+=", "!", "true", "&&", "b", "--", ">=", "c", "?", "d", ":", "e", "f", ""]);
        assert_eq!(toks[3].kind, TokKind::Bool);
        assert_eq!(toks[4].line, 2);
    }
}
