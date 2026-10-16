//! The JSON a manifest is read as (C# `JsonDocument.Parse` with `CommentHandling.Skip`, `AllowTrailingCommas` and
//! `MaxDepth = 16`): standard JSON plus `//` and `/* */` comments and a comma before a closing bracket. Every value
//! keeps its source text ([`Node::raw`]), because the loader writes numbers as the manifest spells them and quotes
//! short excerpts of what it refused. Objects keep every member in order, a name written twice included: the loader
//! notes the repeat and reads the last, as `JsonElement.TryGetProperty` does.

/// Deeper nesting than this is refused (the root object is depth 1).
pub const MAX_DEPTH: usize = 16;

/// A parsed value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value<'a> {
    Null,
    Bool(bool),
    /// The literal as written (`1e400` stays as it is).
    Number(&'a str),
    String(String),
    Array(Vec<Node<'a>>),
    Object(Vec<(String, Node<'a>)>),
}

/// A value with its source text.
#[derive(Debug, Clone, PartialEq)]
pub struct Node<'a> {
    pub value: Value<'a>,
    /// The value exactly as it is written in the file (`GetRawText`).
    pub raw: &'a str,
}

/// Why the text isn't JSON: the 0-based line the reader stopped on (`JsonException.LineNumber`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub line: usize,
}

impl<'a> Node<'a> {
    pub fn is_null(&self) -> bool {
        matches!(self.value, Value::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.value {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Node<'a>]> {
        match &self.value {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn members(&self) -> &[(String, Node<'a>)] {
        match &self.value {
            Value::Object(m) => m,
            _ => &[],
        }
    }

    pub fn is_object(&self) -> bool {
        matches!(self.value, Value::Object(_))
    }

    pub fn is_number(&self) -> bool {
        matches!(self.value, Value::Number(_))
    }

    /// The member `name` (exact, case-sensitive, as JSON names are), the last one when it is written twice.
    pub fn get(&self, name: &str) -> Option<&Node<'a>> {
        self.members().iter().rev().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// The member `name` unless it is missing or `null`.
    pub fn get_set(&self, name: &str) -> Option<&Node<'a>> {
        self.get(name).filter(|v| !v.is_null())
    }

    /// The number as a double (`TryGetDouble`): a literal too large reads as infinity, which callers refuse.
    pub fn as_f64(&self) -> Option<f64> {
        match self.value {
            Value::Number(raw) => raw.parse::<f64>().ok(),
            _ => None,
        }
    }

    /// The number as a 32-bit integer (`TryGetInt32`): digits only, so `1.0` and `1e0` aren't one.
    pub fn as_i32(&self) -> Option<i32> {
        match self.value {
            Value::Number(raw) if !raw.contains(['.', 'e', 'E']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    }

    /// Text for a message: the raw value, cut to 40 characters (`37 + "..."`).
    pub fn short(&self) -> String {
        let n = utf16_len(self.raw);
        if n <= 40 {
            return self.raw.to_owned();
        }
        let mut out = String::new();
        let mut units = 0;
        for c in self.raw.chars() {
            units += c.len_utf16();
            if units > 37 {
                break;
            }
            out.push(c);
        }
        out.push_str("...");
        out
    }
}

/// Length in UTF-16 units, as .NET counts a string.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// A file's text for [`parse`]: UTF-8, its byte order mark dropped, a byte that isn't UTF-8 read as U+FFFD (as .NET
/// reads a string holding one; nothing else in a manifest can hold one).
///
/// Fixed from 0.4.4: a manifest saved with a UTF-8 byte order mark (Notepad's "UTF-8 with BOM", many Windows tools)
/// wasn't JSON to `JsonDocument.Parse(bytes)`, so the whole extension was left out as "isn't valid JSON (line 1)".
/// The mark is no part of the text (`ap_ext_fix_a_manifest_with_a_byte_order_mark_loads`).
pub fn text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes)
}

/// Parses `text` (see [`text`]) as one JSON value.
pub fn parse(text: &str) -> Result<Node<'_>, JsonError> {
    let mut p = Parser { src: text, b: text.as_bytes(), at: 0 };
    p.skip_space()?;
    let node = p.value(1)?;
    p.skip_space()?;
    if p.at < p.b.len() {
        return Err(p.error());
    }
    Ok(node)
}

fn line_at(b: &[u8], at: usize) -> usize {
    b[..at.min(b.len())].iter().filter(|&&c| c == b'\n').count()
}

struct Parser<'a> {
    src: &'a str,
    b: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn error(&self) -> JsonError {
        JsonError { line: line_at(self.b, self.at) }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }

    /// White space and comments.
    fn skip_space(&mut self) -> Result<(), JsonError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.at += 1,
                Some(b'/') => match self.b.get(self.at + 1) {
                    Some(b'/') => {
                        while let Some(c) = self.peek() {
                            if c == b'\n' {
                                break;
                            }
                            self.at += 1;
                        }
                    }
                    Some(b'*') => {
                        let start = self.at;
                        self.at += 2;
                        loop {
                            match self.peek() {
                                None => {
                                    self.at = start;
                                    return Err(self.error());
                                }
                                Some(b'*') if self.b.get(self.at + 1) == Some(&b'/') => {
                                    self.at += 2;
                                    break;
                                }
                                Some(_) => self.at += 1,
                            }
                        }
                    }
                    _ => return Err(self.error()),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Node<'a>, JsonError> {
        let start = self.at;
        let value = match self.peek() {
            Some(b'{') => {
                if depth > MAX_DEPTH {
                    return Err(self.error());
                }
                self.object(depth)?
            }
            Some(b'[') => {
                if depth > MAX_DEPTH {
                    return Err(self.error());
                }
                self.array(depth)?
            }
            Some(b'"') => Value::String(self.string()?),
            Some(b't') => self.word("true", Value::Bool(true))?,
            Some(b'f') => self.word("false", Value::Bool(false))?,
            Some(b'n') => self.word("null", Value::Null)?,
            Some(b'-' | b'0'..=b'9') => self.number()?,
            _ => return Err(self.error()),
        };
        Ok(Node { value, raw: &self.src[start..self.at] })
    }

    fn word(&mut self, word: &str, value: Value<'a>) -> Result<Value<'a>, JsonError> {
        if self.b[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error())
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Value<'a>, JsonError> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.error()),
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(self.error());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.error());
            }
        }
        // A number runs into the next token only through a delimiter.
        if !matches!(self.peek(), None | Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b'/')) {
            return Err(self.error());
        }
        Ok(Value::Number(&self.src[start..self.at]))
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let s = self.b.get(self.at..self.at + 4).ok_or_else(|| self.error())?;
        let mut v = 0u32;
        for &c in s {
            let d = (c as char).to_digit(16).ok_or_else(|| self.error())?;
            v = v * 16 + d;
        }
        self.at += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let run = self.at;
            while let Some(c) = self.peek() {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.at += 1;
            }
            out.push_str(&self.src[run..self.at]);
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = self.peek().ok_or_else(|| self.error())?;
                    self.at += 1;
                    match c {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi)
                                && self.b.get(self.at) == Some(&b'\\')
                                && self.b.get(self.at + 1) == Some(&b'u')
                            {
                                let save = self.at;
                                self.at += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                                } else {
                                    self.at = save;
                                    hi
                                }
                            } else {
                                hi
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                        }
                        _ => {
                            self.at -= 1;
                            return Err(self.error());
                        }
                    }
                }
                _ => return Err(self.error()),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value<'a>, JsonError> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_space()?;
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_space()?;
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    self.skip_space()?;
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        return Ok(Value::Array(items));
                    }
                }
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(self.error()),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value<'a>, JsonError> {
        self.at += 1;
        let mut members = Vec::new();
        self.skip_space()?;
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Value::Object(members));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(self.error());
            }
            let name = self.string()?;
            self.skip_space()?;
            if self.peek() != Some(b':') {
                return Err(self.error());
            }
            self.at += 1;
            self.skip_space()?;
            let value = self.value(depth + 1)?;
            members.push((name, value));
            self.skip_space()?;
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    self.skip_space()?;
                    if self.peek() == Some(b'}') {
                        self.at += 1;
                        return Ok(Value::Object(members));
                    }
                }
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Object(members));
                }
                _ => return Err(self.error()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_trailing_commas_and_raw_text() {
        let n = parse("// head\n{ \"a\": 1.50, /* x */ \"b\": [1, 2,], \"a\": \"\\u00e9\", }").unwrap();
        assert_eq!(n.get("a").and_then(Node::as_str), Some("\u{e9}"));
        assert_eq!(n.members()[0].1.raw, "1.50");
        assert_eq!(n.get("b").and_then(Node::as_array).map(<[_]>::len), Some(2));
    }

    #[test]
    fn errors_say_the_line() {
        assert_eq!(parse("{\n\"a\": 1,\n").unwrap_err(), JsonError { line: 2 });
        assert!(parse("{} x").is_err());
        assert!(parse("[01]").is_err());
        let deep = format!("{}{}", "[".repeat(16), "]".repeat(16));
        assert!(parse(&deep).is_ok());
        let deeper = format!("{}{}", "[".repeat(17), "]".repeat(17));
        assert!(parse(&deeper).is_err());
    }

    #[test]
    fn numbers() {
        let n = parse("[1, 1.0, 1e400, -0]").unwrap();
        let items = n.as_array().unwrap();
        assert_eq!(items[0].as_i32(), Some(1));
        assert_eq!(items[1].as_i32(), None);
        assert_eq!(items[2].as_f64(), Some(f64::INFINITY));
        assert_eq!(items[3].as_i32(), Some(0));
    }
}
