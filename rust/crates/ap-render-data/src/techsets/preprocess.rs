//! The C-like line preprocessor techsetdef text goes through first (C# `TechsetdefPreprocessor`, materials.md §2.1):
//! `#include "name"` (each file once per translation unit), `#if`/`#elif`/`#else`/`#endif` with string comparisons,
//! `#ifdef`/`#ifndef` and `#define`. An undefined name compares as the empty string, so `PLAT_ORBIS == "1"` is false.
//!
//! Every input line becomes one output line (inactive lines and directives become blank ones), and an include's
//! lines replace its directive's, followed by a blank line.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_gdf::ci::fold;

use super::file_name;

/// What [`run`] needs from the library: include resolution and (cached) file lines.
pub(crate) trait Sources {
    /// The file `#include "name"` in `from` names, or `None`.
    fn resolve_include(&self, name: &str, from: &Path) -> Option<PathBuf>;
    /// A file's lines, as `File.ReadAllLines` gives them.
    fn read_lines(&self, path: &Path) -> std::io::Result<Arc<Vec<String>>>;
}

/// Preprocesses `file` and everything it includes. `include_order` gets each file read, first to last; `warnings`
/// gets unresolved includes, stray or unknown directives and unterminated `#if`s.
pub(crate) fn run(
    file: &Path,
    defines: &mut HashMap<String, String>,
    sources: &dyn Sources,
    include_order: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> std::io::Result<String> {
    let mut st = State { out: String::new(), seen: HashSet::new(), defines, sources, include_order, warnings };
    st.process(file)?;
    Ok(st.out)
}

struct State<'a> {
    out: String,
    seen: HashSet<String>,
    defines: &'a mut HashMap<String, String>,
    sources: &'a dyn Sources,
    include_order: &'a mut Vec<PathBuf>,
    warnings: &'a mut Vec<String>,
}

impl State<'_> {
    fn process(&mut self, f: &Path) -> std::io::Result<()> {
        if !self.seen.insert(fold(&f.to_string_lossy())) {
            return Ok(());
        }
        self.include_order.push(f.to_path_buf());
        let lines = self.sources.read_lines(f)?;
        // (parent active, a branch was taken)
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let mut active = true;
        for raw in lines.iter() {
            let line = raw.trim_start();
            let Some(dir) = line.strip_prefix('#') else {
                if active {
                    self.out.push_str(raw);
                }
                self.out.push('\n');
                continue;
            };
            let dir = dir.trim_start();
            let wl = dir.find(|c: char| !c.is_alphabetic()).unwrap_or(dir.len());
            let word = &dir[..wl];
            let mut rest = dir[wl..].trim();
            if word != "include"
                && let Some(cmt) = rest.find("//")
            {
                rest = rest[..cmt].trim();
            }
            match word {
                "include" => {
                    if active {
                        let name = include_name(rest);
                        match self.sources.resolve_include(name, f) {
                            None => self.warnings.push(format!("{}: unresolved #include \"{name}\"", file_name(f))),
                            Some(inc) => self.process(&inc)?,
                        }
                    }
                }
                "if" | "ifdef" | "ifndef" => {
                    let v = match word {
                        "ifdef" => self.defines.contains_key(rest),
                        "ifndef" => !self.defines.contains_key(rest),
                        _ => evaluate(rest, self.defines),
                    };
                    stack.push((active, v));
                    active = active && v;
                }
                "elif" | "else" | "endif" if stack.is_empty() => {
                    self.warnings.push(format!("{}: stray #{word}", file_name(f)));
                    active = true;
                }
                "elif" => {
                    if let Some((pa, taken)) = stack.pop() {
                        let v = !taken && evaluate(rest, self.defines);
                        stack.push((pa, taken || v));
                        active = pa && v;
                    }
                }
                "else" => {
                    if let Some((pa, taken)) = stack.pop() {
                        stack.push((pa, true));
                        active = pa && !taken;
                    }
                }
                "endif" => {
                    if let Some((pa, _)) = stack.pop() {
                        active = pa;
                    }
                }
                "define" => {
                    if active {
                        define(rest, self.defines);
                    }
                }
                _ => self.warnings.push(format!("{}: unknown directive '{line}'", file_name(f))),
            }
            self.out.push('\n');
        }
        if !stack.is_empty() {
            self.warnings.push(format!("{}: unterminated #if", file_name(f)));
        }
        Ok(())
    }
}

/// `"name"` or `<name>`, whichever comes first in the directive; empty when neither does.
fn include_name(rest: &str) -> &str {
    let b = rest.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        let close = match c {
            b'"' => b'"',
            b'<' => b'>',
            _ => continue,
        };
        if let Some(len) = b[i + 1..].iter().position(|&x| x == close)
            && len > 0
        {
            return &rest[i + 1..i + 1 + len];
        }
    }
    ""
}

/// `#define NAME [value]`: the value runs to the end of the line, quotes trimmed; no value is `1`.
fn define(rest: &str, defines: &mut HashMap<String, String>) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let Some(name) = parts.next().filter(|n| !n.is_empty()) else { return };
    let value = match parts.next().map(str::trim_start) {
        Some(v) if !v.is_empty() => v.trim_matches('"').to_owned(),
        _ => "1".to_owned(),
    };
    defines.insert(name.to_owned(), value);
}

/// The tokens of an `#if` expression; anything else is skipped.
fn expr_tokens(expr: &str) -> Vec<String> {
    let s: Vec<char> = expr.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let two: String = s[i..(i + 2).min(s.len())].iter().collect();
        if c == '"' {
            if let Some(len) = s[i + 1..].iter().position(|&x| x == '"') {
                toks.push(s[i..i + len + 2].iter().collect());
                i += len + 2;
                continue;
            }
            i += 1;
        } else if matches!(two.as_str(), "==" | "!=" | "&&" | "||") {
            toks.push(two);
            i += 2;
        } else if matches!(c, '(' | ')' | '!') {
            toks.push(c.to_string());
            i += 1;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == '_') {
                i += 1;
            }
            toks.push(s[start..i].iter().collect());
        } else if c.is_numeric() {
            let start = i;
            while i < s.len() && s[i].is_numeric() {
                i += 1;
            }
            toks.push(s[start..i].iter().collect());
        } else {
            i += 1;
        }
    }
    toks
}

/// Evaluates an `#if` expression: names, `"strings"`, `==`, `!=`, `!`, `&&`, `||`, parentheses, integers and
/// `defined()`. Everything is a string; a non-empty string other than `0` is true.
pub(crate) fn evaluate(expr: &str, defs: &HashMap<String, String>) -> bool {
    let mut e = Expr { toks: expr_tokens(expr), p: 0, defs };
    let v = e.or();
    truthy(&v)
}

fn truthy(s: &str) -> bool {
    !s.is_empty() && s != "0"
}

fn flag(b: bool) -> String {
    if b { "1" } else { "0" }.to_owned()
}

struct Expr<'a> {
    toks: Vec<String>,
    p: usize,
    defs: &'a HashMap<String, String>,
}

impl Expr<'_> {
    fn peek(&self, s: &str) -> bool {
        self.toks.get(self.p).is_some_and(|t| t == s)
    }

    fn or(&mut self) -> String {
        let mut l = self.and();
        while self.peek("||") {
            self.p += 1;
            let r = self.and();
            l = flag(truthy(&l) || truthy(&r));
        }
        l
    }

    fn and(&mut self) -> String {
        let mut l = self.cmp();
        while self.peek("&&") {
            self.p += 1;
            let r = self.cmp();
            l = flag(truthy(&l) && truthy(&r));
        }
        l
    }

    fn cmp(&mut self) -> String {
        let mut l = self.unary();
        while self.peek("==") || self.peek("!=") {
            let eq = self.peek("==");
            self.p += 1;
            let r = self.unary();
            l = flag((l == r) == eq);
        }
        l
    }

    fn unary(&mut self) -> String {
        let Some(t) = self.toks.get(self.p).cloned() else { return String::new() };
        self.p += 1;
        if t == "!" {
            return flag(!truthy(&self.unary()));
        }
        if t == "(" {
            let x = self.or();
            if self.peek(")") {
                self.p += 1;
            }
            return x;
        }
        if let Some(s) = t.strip_prefix('"') {
            return s.strip_suffix('"').unwrap_or(s).to_owned();
        }
        if t.starts_with(|c: char| c.is_numeric()) {
            return t;
        }
        if t == "defined" {
            let paren = self.peek("(");
            if paren {
                self.p += 1;
            }
            let id = self.toks.get(self.p).cloned().unwrap_or_default();
            if self.p < self.toks.len() {
                self.p += 1;
            }
            if paren && self.peek(")") {
                self.p += 1;
            }
            return flag(self.defs.contains_key(&id));
        }
        self.defs.get(&t).cloned().unwrap_or_default()
    }
}
