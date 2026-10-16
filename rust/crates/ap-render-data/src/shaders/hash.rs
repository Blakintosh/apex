//! The MD4 hashes that name shader cache files (C# `Md4`, `CacheHash` and the shader half of `CacheKeys`).
//!
//! Consolidation: `hashing.rs` is the cache pipeline's home for these. This private copy keeps the shader cache
//! working before that lands; when it does, `CacheHash`, `Md4`, `define_key` and `file_signature` here should become
//! re-exports of it (the signature memo, C# `SignatureStore`, lives there too).

use std::fmt;
use std::io::Read;
use std::path::Path;

use super::define::ShaderDefine;

/// A 128-bit ToolsGfx cache hash (an MD4 digest), kept in digest byte order. Cache file names print it as four
/// little-endian words (`%08x` x4), so each 4-byte group reads byte-reversed against the usual MD4 hex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CacheHash(pub [u8; 16]);

impl CacheHash {
    /// The all-zero hash: the deps key of an empty define list.
    pub const ZERO: CacheHash = CacheHash([0; 16]);

    /// The first little-endian word. APE's define-key loop restarts the chain when it is 0.
    pub fn word0(&self) -> u32 {
        self.word(0)
    }

    fn word(&self, i: usize) -> u32 {
        u32::from_le_bytes([self.0[i * 4], self.0[i * 4 + 1], self.0[i * 4 + 2], self.0[i * 4 + 3]])
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; 16]
    }

    /// The 32-character lower-case form in cache file names (`%08x` x4 over the little-endian words).
    pub fn to_file_name(&self) -> String {
        format!("{:08x}{:08x}{:08x}{:08x}", self.word(0), self.word(1), self.word(2), self.word(3))
    }

    /// The plain digest hex (byte order), as `_deps` files and `filesignature.db` store it.
    pub fn to_digest_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parses the [`to_file_name`](Self::to_file_name) form; `None` unless it is exactly 32 hex digits.
    pub fn parse_file_name(text: &str) -> Option<CacheHash> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut d = [0u8; 16];
        for i in 0..4 {
            let w = u32::from_str_radix(&text[i * 8..i * 8 + 8], 16).ok()?;
            d[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        Some(CacheHash(d))
    }
}

impl fmt::Display for CacheHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_file_name())
    }
}

/// Standard MD4 (RFC 1320), incremental: [`append`](Md4::append) any number of slices, then
/// [`finish`](Md4::finish). APE wraps it in an MD5-shaped context; the two entry points it uses are
/// [`seeded`] and [`chain`].
#[derive(Clone)]
pub struct Md4 {
    state: [u32; 4],
    buffer: [u8; 64],
    buffered: usize,
    length: u64,
}

impl Default for Md4 {
    fn default() -> Self {
        Md4 { state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476], buffer: [0; 64], buffered: 0, length: 0 }
    }
}

impl Md4 {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds more message bytes.
    pub fn append(&mut self, mut data: &[u8]) {
        self.length += data.len() as u64;
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered < 64 {
                return;
            }
            let block = self.buffer;
            self.transform(&block);
            self.buffered = 0;
        }
        while data.len() >= 64 {
            let (block, rest) = data.split_at(64);
            self.transform(block);
            data = rest;
        }
        self.buffer[..data.len()].copy_from_slice(data);
        self.buffered = data.len();
    }

    /// Pads, finalises and returns the digest (the four state words, little-endian).
    pub fn finish(mut self) -> CacheHash {
        let bits = self.length.wrapping_mul(8);
        let mut pad = [0u8; 72];
        pad[0] = 0x80;
        let pad_len = ((55 - self.buffered as isize) & 63) as usize + 1;
        pad[pad_len..pad_len + 8].copy_from_slice(&bits.to_le_bytes());
        self.append(&pad[..pad_len + 8]);
        let mut d = [0u8; 16];
        for (i, w) in self.state.iter().enumerate() {
            d[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        CacheHash(d)
    }

    fn transform(&mut self, block: &[u8]) {
        let mut x = [0u32; 16];
        for (i, w) in x.iter_mut().enumerate() {
            *w = u32::from_le_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        let f = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
        let g = |x: u32, y: u32, z: u32| (x & y) | (x & z) | (y & z);
        let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
        for k in (0..16).step_by(4) {
            a = a.wrapping_add(f(b, c, d)).wrapping_add(x[k]).rotate_left(3);
            d = d.wrapping_add(f(a, b, c)).wrapping_add(x[k + 1]).rotate_left(7);
            c = c.wrapping_add(f(d, a, b)).wrapping_add(x[k + 2]).rotate_left(11);
            b = b.wrapping_add(f(c, d, a)).wrapping_add(x[k + 3]).rotate_left(19);
        }
        const K2: u32 = 0x5a82_7999;
        for k in 0..4 {
            a = a.wrapping_add(g(b, c, d)).wrapping_add(x[k]).wrapping_add(K2).rotate_left(3);
            d = d.wrapping_add(g(a, b, c)).wrapping_add(x[k + 4]).wrapping_add(K2).rotate_left(5);
            c = c.wrapping_add(g(d, a, b)).wrapping_add(x[k + 8]).wrapping_add(K2).rotate_left(9);
            b = b.wrapping_add(g(c, d, a)).wrapping_add(x[k + 12]).wrapping_add(K2).rotate_left(13);
        }
        const K3: u32 = 0x6ed9_eba1;
        for k in [0, 2, 1, 3] {
            a = a.wrapping_add(h(b, c, d)).wrapping_add(x[k]).wrapping_add(K3).rotate_left(3);
            d = d.wrapping_add(h(a, b, c)).wrapping_add(x[k + 8]).wrapping_add(K3).rotate_left(9);
            c = c.wrapping_add(h(d, a, b)).wrapping_add(x[k + 4]).wrapping_add(K3).rotate_left(11);
            b = b.wrapping_add(h(c, d, a)).wrapping_add(x[k + 12]).wrapping_add(K3).rotate_left(15);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

/// APE `Gfx_Md4Seeded`: `MD4(u32le(0) || data)`.
pub fn seeded(data: &[u8]) -> CacheHash {
    let mut md = Md4::new();
    md.append(&[0; 4]);
    md.append(data);
    md.finish()
}

/// APE `Gfx_Md4Chain`: `MD4(previous digest || data)`.
pub fn chain(previous: CacheHash, data: &[u8]) -> CacheHash {
    let mut md = Md4::new();
    md.append(&previous.0);
    md.append(data);
    md.finish()
}

/// The bytes .NET's `Encoding.ASCII` encodes a string to: each character above 0x7F becomes `?`.
pub(crate) fn ascii_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect()
}

/// The shader `_deps` key (APE 0x14059C160) over the caller's ordered define list:
/// `h = 0; for (name, value): h = h.word0 == 0 ? seeded(name) : chain(h, name); h = chain(h, value)`. Strings are
/// ASCII without a terminator. An empty list gives [`CacheHash::ZERO`]. The implicit compile macros
/// (`TOOLSGFX`, `USING_HLSL`, `IS_*_SHADER`) are not part of it.
pub fn define_key(defines: &[ShaderDefine]) -> CacheHash {
    let mut h = CacheHash::ZERO;
    for d in defines {
        let name = ascii_bytes(&d.name);
        h = if h.word0() == 0 { seeded(&name) } else { chain(h, &name) };
        h = chain(h, &ascii_bytes(&d.value));
    }
    h
}

/// APE's `DataSignature` of a file: `MD4(u32le(0) || file bytes)`. (The C# memoises these per path, write time and
/// size; that memo belongs with `hashing.rs`.)
pub fn file_signature(path: &Path) -> std::io::Result<CacheHash> {
    let mut file = std::fs::File::open(path)?;
    let mut md = Md4::new();
    md.append(&[0; 4]);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        md.append(&buf[..n]);
    }
    Ok(md.finish())
}
