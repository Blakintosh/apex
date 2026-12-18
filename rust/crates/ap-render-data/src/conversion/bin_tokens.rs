//! The binary export format, `*.xmodel_bin` and `*.xanim_bin` (C# `BinTokenStream` and `BinTokenReader`, AP-DATA-57).
//!
//! A file is `"*LZ4*" u32 size` and one raw LZ4 block. The payload is a stream of tokens, each starting 4-aligned
//! with a u16 CRC-16 that encodes (name, data type), then its naturally aligned value. The token table and layouts
//! follow CallOfFile, which APE uses in the same order. Values convert as APE's token readers (0x140054DB0,
//! 0x140055DA0) do, so floats round the same: 16-bit vectors are `divss 32767.0`, 8-bit colours `x * (1/255)`.
//!
//! C# had two readers, one per converter; this is one. The only difference is that an xmodel_bin holding a notetrack
//! `FRAME` token now fails at "expecting …" rather than at "unknown token".

use crate::io::{DataError, DataResult, read_all};
use std::path::Path;

/// The layout of a token's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Comment,
    Section,
    UShort,
    UInt,
    Int,
    Vector48Bit,
    Vector316Bit,
    Float,
    Vector2,
    Vector3,
    Vector4,
    BoneWeight,
    UvSet,
    UShortString,
    UShortStringX3,
    FrameNote,
    BoneInfo,
    Tri,
    Tri16,
}

fn lookup(hash: u16) -> Option<(&'static str, Kind)> {
    use Kind::*;
    Some(match hash {
        0x8738 => (";", Comment),
        0xC355 => ("//", Comment),
        0x37FF => ("AMBIENTCOLOR", Vector4),
        0x7AAC => ("ANIMATION", Section),
        0x83C7 => ("BLINN", Vector2),
        0xDD9A => ("BONE", UShort),
        0xF1AB => ("BONE", BoneWeight),
        0xF099 => ("BONE", BoneInfo),
        0xEA46 => ("BONES", UShort),
        0xC835 => ("COEFFS", Vector2),
        0x6DD8 => ("COLOR", Vector48Bit),
        0xBCD4 => ("FIRSTFRAME", UShort),
        0xC723 => ("FRAME", UInt),
        0x1675 => ("FRAME", FrameNote),
        0x92D3 => ("FRAMERATE", UShort),
        0xFE0C => ("GLOW", Vector2),
        0x4265 => ("INCANDESCENCE", Vector4),
        0xA700 => ("MATERIAL", UShortStringX3),
        0x46C8 => ("MODEL", Section),
        0x89EC => ("NORMAL", Vector316Bit),
        0x4643 => ("NOTETRACK", UShort),
        0xC7F3 => ("NOTETRACKS", Section),
        0x76BA => ("NUMBONES", UShort),
        0xBE92 => ("NUMFACES", UInt),
        0xB917 => ("NUMFRAMES", UInt),
        0x7A6C => ("NUMKEYS", UShort),
        0xA1B2 => ("NUMMATERIALS", UShort),
        0x62AF => ("NUMOBJECTS", UShort),
        0x9279 => ("NUMPARTS", UShort),
        0x9016 => ("NUMTRACKS", UShort),
        0x950D => ("NUMVERTS", UShort),
        0x2AEC => ("NUMVERTS32", UInt),
        0x87D4 => ("OBJECT", UShortString),
        0x9383 => ("OFFSET", Vector3),
        0x745A => ("PART", UShort),
        0x360B => ("PART", UShortString),
        0x5CD2 => ("PHONG", Float),
        0x7D76 => ("REFLECTIVE", Vector2),
        0xE593 => ("REFLECTIVECOLOR", Vector4),
        0x7E24 => ("REFRACTIVE", Vector2),
        0x1C56 => ("SCALE", Vector3),
        0x317C => ("SPECULARCOLOR", Vector4),
        0x6DAB => ("TRANSPARENCY", Vector4),
        0x562F => ("TRI", Tri),
        0x6711 => ("TRI16", Tri16),
        0x1AD4 => ("UV", UvSet),
        0x24D1 => ("VERSION", UShort),
        0x8F03 => ("VERT", UShort),
        0xB097 => ("VERT32", UInt),
        0xDCFD => ("X", Vector316Bit),
        0xCCDC => ("Y", Vector316Bit),
        0xFCBF => ("Z", Vector316Bit),
        0x1FC2 => ("NUMSBONES", Int),
        0xB35E => ("NUMSWEIGHTS", Int),
        0xEF69 => ("QUATERNION", Vector4),
        0xA65B => ("NUMIKPITCHLAYERS", Int),
        0x1D7D => ("IKPITCHLAYER", UInt),
        0xA58B => ("ROTATION", Vector3),
        0x7836 => ("NUMCOSMETICBONES", Int),
        0x6EEE => ("EXTRA", Vector4),
        _ => return None,
    })
}

/// A decoded token. Integers go in `i0`/`i1`, floats in `f`, the (first) string in `s` as raw Latin-1 bytes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Token {
    pub name: &'static str,
    pub kind: Option<Kind>,
    pub i0: i32,
    pub i1: i32,
    pub f: [f32; 4],
    pub s: Vec<u8>,
}

impl Token {
    pub fn is(&self, name: &str) -> bool {
        self.name == name
    }
}

/// Reads and decompresses a `*_BIN` file: `"*LZ4*"`, `u32 size`, one LZ4 block.
pub(crate) fn read_bin_file(path: &Path) -> DataResult<Vec<u8>> {
    let raw = read_all(path)?;
    decompress_bin(&raw, &path.display().to_string())
}

/// [`read_bin_file`] over bytes already read.
pub(crate) fn decompress_bin(raw: &[u8], label: &str) -> DataResult<Vec<u8>> {
    if raw.len() < 9 || &raw[..5] != b"*LZ4*" {
        return Err(DataError::Invalid(format!("Not an LZ4 *_BIN file: {label}")));
    }
    let size = i32::from_le_bytes([raw[5], raw[6], raw[7], raw[8]]);
    let size = usize::try_from(size).map_err(|_| DataError::Invalid(format!("*_BIN file has a negative size: {label}")))?;
    let mut out = vec![0u8; size];
    match lz4_flex::block::decompress_into(&raw[9..], &mut out) {
        Ok(got) if got == size => Ok(out),
        Ok(got) => Err(DataError::Invalid(format!("*_BIN block decoded to {got} bytes, header says {size}: {label}"))),
        Err(e) => Err(DataError::Invalid(format!("*_BIN block does not decode to {size} bytes ({e}): {label}"))),
    }
}

/// A sequential token reader with one token of look-ahead. Comments are skipped.
pub(crate) struct TokenStream<'a> {
    buf: &'a [u8],
    pos: usize,
    label: &'a str,
    peeked: Option<Option<Token>>,
}

fn align(p: usize, a: usize) -> usize {
    (p + a - 1) & !(a - 1)
}

impl<'a> TokenStream<'a> {
    pub fn new(buf: &'a [u8], label: &'a str) -> Self {
        TokenStream { buf, pos: 0, label, peeked: None }
    }

    /// Undecoded bytes left: bounds counts read from the file before sizing collections by them.
    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    pub fn error(&self, msg: impl std::fmt::Display) -> DataError {
        DataError::Invalid(format!("{}: {msg}", self.label))
    }

    fn eof(&self) -> DataError {
        self.error("unexpected end of data")
    }

    fn take<const N: usize>(&mut self) -> DataResult<[u8; N]> {
        let end = self.pos.checked_add(N).filter(|&e| e <= self.buf.len()).ok_or_else(|| self.eof())?;
        let mut out = [0u8; N];
        out.copy_from_slice(&self.buf[self.pos..end]);
        self.pos = end;
        Ok(out)
    }

    fn u8(&mut self) -> DataResult<u8> {
        Ok(self.take::<1>()?[0])
    }

    fn u16(&mut self) -> DataResult<u16> {
        Ok(u16::from_le_bytes(self.take()?))
    }

    fn i16(&mut self) -> DataResult<i16> {
        Ok(i16::from_le_bytes(self.take()?))
    }

    fn i32(&mut self) -> DataResult<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    fn f32(&mut self) -> DataResult<f32> {
        Ok(f32::from_le_bytes(self.take()?))
    }

    fn align(&mut self, a: usize) {
        self.pos = align(self.pos, a);
    }

    /// NUL-terminated, then aligned to 4 (APE reads strings in 4-byte chunks).
    fn string(&mut self) -> DataResult<Vec<u8>> {
        let start = self.pos.min(self.buf.len());
        let len = self.buf[start..].iter().position(|&b| b == 0).ok_or_else(|| self.error("unterminated string"))?;
        let s = self.buf[start..start + len].to_vec();
        self.pos = align(start + len + 1, 4);
        Ok(s)
    }

    fn vec316(&mut self) -> DataResult<[f32; 4]> {
        self.align(2);
        let x = f32::from(self.i16()?) / 32767.0;
        let y = f32::from(self.i16()?) / 32767.0;
        let z = f32::from(self.i16()?) / 32767.0;
        Ok([x, y, z, 0.0])
    }

    fn read_raw(&mut self) -> DataResult<Option<Token>> {
        loop {
            self.align(4);
            if self.pos + 2 > self.buf.len() {
                return Ok(None);
            }
            let at = self.pos;
            let hash = self.u16()?;
            let Some((name, kind)) = lookup(hash) else {
                return Err(self.error(format_args!("unknown token 0x{hash:04X} at {at}.")));
            };
            let mut t = Token { name, kind: Some(kind), ..Token::default() };
            match kind {
                Kind::Comment => {
                    self.align(4);
                    self.string()?;
                    continue;
                }
                Kind::Section => {}
                Kind::BoneInfo => {
                    self.align(4);
                    t.i0 = self.i32()?;
                    t.i1 = self.i32()?;
                    t.s = self.string()?;
                }
                Kind::UShort => {
                    self.align(2);
                    t.i0 = i32::from(self.u16()?);
                }
                Kind::UShortString => {
                    self.align(2);
                    t.i0 = i32::from(self.u16()?);
                    t.s = self.string()?;
                }
                Kind::UShortStringX3 => {
                    self.align(2);
                    t.i0 = i32::from(self.u16()?);
                    t.s = self.string()?;
                    self.string()?;
                    self.string()?;
                }
                Kind::Int | Kind::UInt => {
                    self.align(4);
                    t.i0 = self.i32()?;
                }
                Kind::Float => {
                    self.align(4);
                    t.f[0] = self.f32()?;
                }
                Kind::Vector2 | Kind::Vector3 | Kind::Vector4 => {
                    self.align(4);
                    let n = match kind {
                        Kind::Vector2 => 2,
                        Kind::Vector3 => 3,
                        _ => 4,
                    };
                    for slot in &mut t.f[..n] {
                        *slot = self.f32()?;
                    }
                }
                Kind::Vector316Bit => t.f = self.vec316()?,
                Kind::Vector48Bit => {
                    self.align(4);
                    const K: f32 = f32::from_bits(0x3B80_8081); // 1/255 as APE stores it
                    for slot in &mut t.f {
                        *slot = f32::from(self.u8()?) * K;
                    }
                }
                Kind::BoneWeight => {
                    self.align(2);
                    t.i0 = i32::from(self.u16()?);
                    t.f[0] = self.f32()?;
                }
                Kind::Tri => {
                    t.i0 = i32::from(self.u8()?);
                    t.i1 = i32::from(self.u8()?);
                }
                Kind::Tri16 => {
                    self.align(4);
                    t.i0 = i32::from(self.u16()?);
                    t.i1 = i32::from(self.u16()?);
                }
                Kind::UvSet => {
                    let n = self.u16()?;
                    t.i0 = i32::from(n);
                    for i in 0..n {
                        let (u, v) = (self.f32()?, self.f32()?);
                        if i == 0 {
                            t.f[0] = u;
                            t.f[1] = v;
                        }
                    }
                }
                Kind::FrameNote => {
                    self.align(4);
                    t.i0 = self.i32()?;
                    t.s = self.string()?;
                }
            }
            return Ok(Some(t));
        }
    }

    /// The next non-comment token without consuming it; `None` at the end.
    pub fn peek(&mut self) -> DataResult<Option<&Token>> {
        if self.peeked.is_none() {
            let t = self.read_raw()?;
            self.peeked = Some(t);
        }
        Ok(self.peeked.as_ref().and_then(|t| t.as_ref()))
    }

    /// Consumes the next token; `None` at the end.
    pub fn next(&mut self) -> DataResult<Option<Token>> {
        self.peek()?;
        Ok(self.peeked.take().flatten())
    }

    /// True when the next token is `name` (and of `kind`, when given).
    pub fn next_is(&mut self, name: &str, kind: Option<Kind>) -> DataResult<bool> {
        Ok(self.peek()?.is_some_and(|t| t.name == name && kind.is_none_or(|k| t.kind == Some(k))))
    }

    /// Consumes a token that must be `name` (and of `kind`, when given).
    pub fn expect(&mut self, name: &str, kind: Option<Kind>) -> DataResult<Token> {
        let found = self.peek()?.map(|t| (t.name, t.kind));
        match found {
            Some((n, k)) if n == name && kind.is_none_or(|want| k == Some(want)) => self.next()?.ok_or_else(|| self.eof()),
            Some((n, _)) => Err(self.error(format_args!("expecting {name} token, found {n}."))),
            None => Err(self.error(format_args!("expecting {name} token, found end of file."))),
        }
    }

    /// Skips whole tokens until (`name`, `kind`) is next; false at the end.
    pub fn skip_to(&mut self, name: &str, kind: Kind) -> DataResult<bool> {
        while let Some(t) = self.peek()? {
            if t.name == name && t.kind == Some(kind) {
                return Ok(true);
            }
            self.next()?;
        }
        Ok(false)
    }
}

/// Latin-1 bytes as a `String` (each byte one char).
pub(crate) fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(hash: u16) -> Vec<u8> {
        hash.to_le_bytes().to_vec()
    }

    #[test]
    fn ap_data_57_tokens_align_and_convert_like_ape() -> DataResult<()> {
        let mut b = Vec::new();
        b.extend(tok(0x46C8)); // MODEL
        b.extend([0, 0]);
        b.extend(tok(0x24D1)); // VERSION 7
        b.extend(7u16.to_le_bytes());
        b.extend(tok(0x8738)); // comment "hi"
        b.extend([0, 0]);
        b.extend(*b"hi\0\0");
        b.extend(tok(0x89EC)); // NORMAL (-32767, 0, 32767)
        b.extend((-32767i16).to_le_bytes());
        b.extend(0i16.to_le_bytes());
        b.extend(32767i16.to_le_bytes());
        b.extend(tok(0x6DD8)); // COLOR
        b.extend([0, 0, 255, 128, 0, 1]);
        let mut ts = TokenStream::new(&b, "t");
        ts.expect("MODEL", None)?;
        assert_eq!(ts.expect("VERSION", None)?.i0, 7);
        assert_eq!(ts.expect("NORMAL", None)?.f[..3], [-1.0, 0.0, 1.0]);
        let c = ts.expect("COLOR", None)?;
        assert_eq!(c.f, [1.0, 128.0 * 0.003_921_569, 0.0, 0.003_921_569]);
        assert!(ts.next()?.is_none());
        let mut bad = TokenStream::new(&[0x34, 0x12], "t");
        assert!(bad.next().is_err());
        assert!(decompress_bin(b"*LZ4", "x").is_err());
        Ok(())
    }
}
