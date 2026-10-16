//! The text encoding of GDT files: the machine's ANSI code page, as APE reads and writes them (Windows-1252 on a
//! Western install, so `é` is the single byte `E9`). Nearly every GDT is plain ASCII, which every code page agrees on;
//! only the rare accented display name depends on this. A character the code page has no byte for can't be stored,
//! so the save refuses it (`can_hold`) rather than letting APE read back something else.

use std::borrow::Cow;

use encoding_rs::{Encoding, WINDOWS_1252};

/// A GDT code page. `ap-files` makes it from the machine's ANSI code page (`GetACP`); tests use `western()`.
#[derive(Clone, Copy, Debug)]
pub struct GdtEncoding(&'static Encoding);

impl GdtEncoding {
    /// The code page `cp`, or Windows-1252 when it has no single-byte or multi-byte table we know (as C# falls back).
    pub fn for_code_page(cp: u16) -> GdtEncoding {
        GdtEncoding(codepage::to_encoding(cp).unwrap_or(WINDOWS_1252))
    }

    /// Windows-1252, the Western default.
    pub fn western() -> GdtEncoding {
        GdtEncoding(WINDOWS_1252)
    }

    /// The code page's name for messages, as C# shows `Encoding.WebName` (`windows-1252`). encoding_rs names differ
    /// from .NET's for a few East Asian code pages (949 is `EUC-KR`, not `ks_c_5601-1987`).
    pub fn name(&self) -> &'static str {
        self.0.name()
    }

    /// Decodes a quoted-string body. Never fails: a byte with no character becomes U+FFFD. ASCII is borrowed as is.
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        if bytes.is_ascii() {
            // ASCII is valid UTF-8.
            return Cow::Borrowed(std::str::from_utf8(bytes).unwrap_or_default());
        }
        self.0.decode_without_bom_handling(bytes).0
    }

    /// Encodes `s`, or `Err` with the first character the code page can't hold.
    pub fn encode<'a>(&self, s: &'a str) -> Result<Cow<'a, [u8]>, String> {
        if s.is_ascii() {
            return Ok(Cow::Borrowed(s.as_bytes()));
        }
        let (bytes, _, unmappable) = self.0.encode(s);
        if unmappable {
            return Err(self.first_unholdable(s).unwrap_or_default());
        }
        Ok(bytes)
    }

    /// Whether a GDT can hold `s`; if not, the first character it can't.
    pub fn can_hold(&self, s: &str) -> Result<(), String> {
        match self.first_unholdable(s) {
            Some(bad) => Err(bad),
            None => Ok(()),
        }
    }

    fn first_unholdable(&self, s: &str) -> Option<String> {
        if s.is_ascii() {
            return None;
        }
        s.chars().filter(|c| !c.is_ascii()).find_map(|c| {
            let mut buf = [0u8; 4];
            let (_, _, unmappable) = self.0.encode(c.encode_utf8(&mut buf));
            unmappable.then(|| c.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn western_is_one_byte_per_accented_letter() {
        let e = GdtEncoding::western();
        assert_eq!(e.encode("é").unwrap().as_ref(), &[0xE9]);
        assert_eq!(e.decode(&[0xE9]), "é");
        assert_eq!(e.decode(b"plain"), "plain");
    }

    #[test]
    fn a_character_the_code_page_lacks_is_refused() {
        let e = GdtEncoding::western();
        assert_eq!(e.can_hold("Havoc 漢"), Err("漢".to_string()));
        assert!(e.encode("x漢").is_err());
        assert!(e.can_hold("Havoc é").is_ok());
    }
}
