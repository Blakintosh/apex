//! `asset://` links (C# `Services/AssetLink.cs`), pure: `asset://<name>[.<type>][?stock=clone&map=<map>]`, as Radiant
//! opens one (`asset://ar_standard.bulletweapon`). Apex is started with the link as its argument, or has it forwarded
//! to the running Apex (`ap-files::links`).
//!
//! The asset's type is what follows the last `.`; without one the type is empty and any type matches. A query of
//! `?stock=clone` opens the stock asset's Create local copy dialog, and `map=` names the map or mod the copy goes into.
//! Percent-escapes are decoded the way .NET's `Uri.UnescapeDataString` does, and every length is counted in UTF-16
//! units, as C# counts them.

use std::fmt::{self, Write as _};

/// The scheme every link starts with (compared ignoring ASCII case).
pub const SCHEME: &str = "asset://";
/// A link longer than this many UTF-16 units is refused.
pub const MAX_LINK_LEN: usize = 1024;
/// A `map=` value longer than this many UTF-16 units is ignored.
pub const MAX_MAP_LEN: usize = 260;

/// Why a link was refused. C# answered `null` for all of them; the reason is what the notice can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// Not an `asset://` link at all.
    #[error("not an asset link")]
    NotALink,
    /// Longer than [`MAX_LINK_LEN`].
    #[error("the link is longer than {MAX_LINK_LEN} characters")]
    TooLong,
    /// No name before the type (`asset://`, `asset://.bulletweapon`).
    #[error("the link names no asset")]
    NoName,
    /// The name holds `/`, `\`, `"`, CR or LF.
    #[error("the asset name holds a character a name can't hold")]
    BadName,
    /// The type holds a space, `/`, `\` or `"`.
    #[error("the asset type holds a character a type can't hold")]
    BadType,
}

/// A parsed link. Equality is by value, so a link read back from [`fmt::Display`] equals the one written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssetLink {
    /// The asset's name, trimmed.
    pub name: String,
    /// The type after the last `.`; empty for any type.
    pub type_name: String,
    /// `?stock=clone`: the link asks for the Create local copy dialog on the stock asset.
    pub stock_clone: bool,
    /// The map or mod the copy goes into (`?map=`); empty when the link names none. Only written back with
    /// `stock_clone`, as C# does.
    pub map: String,
}

/// Whether `arg` is meant as a link (starts with `asset://`, any ASCII case), well-formed or not.
#[must_use]
pub fn is_link(arg: &str) -> bool {
    arg.as_bytes().get(..SCHEME.len()).is_some_and(|head| head.eq_ignore_ascii_case(SCHEME.as_bytes()))
}

impl AssetLink {
    /// A link to `name` of `type_name` with no query.
    #[must_use]
    pub fn new(name: &str, type_name: &str) -> Self {
        Self { name: name.to_owned(), type_name: type_name.to_owned(), ..Self::default() }
    }

    /// Parses `text`: percent-escapes decoded, a trailing `/` (some launchers add one) ignored. Without a `.` the type
    /// is empty. The rejections are the ones AP-BOOT-17 lists.
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        if !is_link(text) {
            return Err(LinkError::NotALink);
        }
        if utf16_len(text) > MAX_LINK_LEN {
            return Err(LinkError::TooLong);
        }
        let mut raw = &text[SCHEME.len()..];
        let (mut stock_clone, mut map) = (false, String::new());
        if let Some(q) = raw.find('?') {
            for pair in raw[q + 1..].split('&').filter(|p| !p.is_empty()) {
                let (key, value) = match pair.split_once('=') {
                    Some((key, value)) => (key, Some(value)),
                    None => (pair, None),
                };
                // `+` is a space in a query, before the escapes are read (so `%2B` stays a plus).
                let key = unescape(&key.replace('+', " ")).trim().to_owned();
                let value = value.map_or_else(String::new, |v| unescape(&v.replace('+', " ")).trim().to_owned());
                if key.eq_ignore_ascii_case("stock") && value.eq_ignore_ascii_case("clone") {
                    stock_clone = true;
                } else if key.eq_ignore_ascii_case("map")
                    && utf16_len(&value) <= MAX_MAP_LEN
                    && !value.contains(['"', '\r', '\n', '\0'])
                {
                    map = value;
                }
            }
            raw = &raw[..q];
        }
        let body = unescape(raw);
        let body = body.trim().trim_end_matches('/');
        let (name, type_name) = match body.rfind('.') {
            Some(dot) => (body[..dot].trim(), body[dot + 1..].trim()),
            None => (body.trim(), ""),
        };
        if name.is_empty() {
            return Err(LinkError::NoName);
        }
        if name.contains(['/', '\\', '"', '\r', '\n']) {
            return Err(LinkError::BadName);
        }
        if type_name.contains([' ', '/', '\\', '"']) {
            return Err(LinkError::BadType);
        }
        Ok(Self { name: name.to_owned(), type_name: type_name.to_owned(), stock_clone, map })
    }
}

impl fmt::Display for AssetLink {
    /// `asset://name.type`, and with a stock copy `?stock=clone[&map=<escaped map>]`. The name and type are written as
    /// they are, as C# writes them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(SCHEME)?;
        f.write_str(&self.name)?;
        if !self.type_name.is_empty() {
            write!(f, ".{}", self.type_name)?;
        }
        if self.stock_clone {
            f.write_str("?stock=clone")?;
            if !self.map.is_empty() {
                write!(f, "&map={}", escape(&self.map))?;
            }
        }
        Ok(())
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `Uri.UnescapeDataString`: every `%XX` that forms valid UTF-8 together with its neighbours becomes that text; a `%`
/// not followed by two hex digits, and escaped bytes that are not valid UTF-8, stay as they were written.
#[must_use]
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let escape_at = |at: usize| -> Option<u8> {
        if bytes.get(at) != Some(&b'%') {
            return None;
        }
        Some(hex_value(*bytes.get(at + 1)?)? << 4 | hex_value(*bytes.get(at + 2)?)?)
    };
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if escape_at(at).is_none() {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        // A run of consecutive escapes decodes together: one character may span several of them.
        let start = at;
        let mut run: Vec<u8> = Vec::new();
        while let Some(byte) = escape_at(at) {
            run.push(byte);
            at += 3;
        }
        let mut done = 0;
        while done < run.len() {
            match std::str::from_utf8(&run[done..]) {
                Ok(valid) => {
                    out.extend_from_slice(valid.as_bytes());
                    done = run.len();
                }
                Err(e) => {
                    out.extend_from_slice(&run[done..done + e.valid_up_to()]);
                    done += e.valid_up_to();
                    // The bytes that are not UTF-8 keep their original spelling.
                    let bad = e.error_len().unwrap_or(run.len() - done);
                    for k in done..done + bad {
                        out.extend_from_slice(&bytes[start + 3 * k..start + 3 * k + 3]);
                    }
                    done += bad;
                }
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `Uri.EscapeDataString`: everything but `A-Z a-z 0-9 - . _ ~` as upper-case `%XX` of its UTF-8 bytes.
#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests;
