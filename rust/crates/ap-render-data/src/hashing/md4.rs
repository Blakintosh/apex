//! MD4 (RFC 1320), incremental (C# `Md4`). APE wraps it in an MD5-shaped context (`sub_1401F3260`); its two entry
//! points are reproduced by [`Md4::seeded`] (0x1401F3940) and [`Md4::chain`] (0x1401F39B0).

use super::CacheHash;

/// An MD4 in progress: [`Md4::append`] any number of slices, then [`Md4::finish`].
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
        self.length = self.length.wrapping_add(data.len() as u64);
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
        let mut blocks = data.chunks_exact(64);
        for block in &mut blocks {
            self.transform(block);
        }
        let rest = blocks.remainder();
        self.buffer[..rest.len()].copy_from_slice(rest);
        self.buffered = rest.len();
    }

    /// Pads, finalises and returns the digest (the four state words, little-endian).
    pub fn finish(mut self) -> CacheHash {
        let bits = self.length.wrapping_mul(8);
        let mut pad = [0u8; 72];
        pad[0] = 0x80;
        let pad_len = ((55usize.wrapping_sub(self.buffered)) & 63) + 1;
        pad[pad_len..pad_len + 8].copy_from_slice(&bits.to_le_bytes());
        self.append(&pad[..pad_len + 8]);
        let mut d = [0u8; 16];
        for (i, w) in self.state.iter().enumerate() {
            d[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        CacheHash::from_digest(d)
    }

    /// Plain MD4 of `data`.
    pub fn hash(data: &[u8]) -> CacheHash {
        let mut md = Md4::new();
        md.append(data);
        md.finish()
    }

    /// APE `Gfx_Md4Seeded`: `MD4(u32le(seed) || data)`; the seed is always 0 in practice.
    pub fn seeded(data: &[u8], seed: u32) -> CacheHash {
        let mut md = Md4::new();
        md.append(&seed.to_le_bytes());
        md.append(data);
        md.finish()
    }

    /// APE `Gfx_Md4Chain`: `MD4(previous digest || data)`.
    pub fn chain(previous: CacheHash, data: &[u8]) -> CacheHash {
        let mut md = Md4::new();
        md.append(&previous.digest());
        md.append(data);
        md.finish()
    }

    fn transform(&mut self, block: &[u8]) {
        let mut x = [0u32; 16];
        for (i, w) in x.iter_mut().enumerate() {
            *w = u32::from_le_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;

        // Round 1: F(x,y,z) = (x & y) | (~x & z), shifts 3/7/11/19.
        for k in (0..16).step_by(4) {
            a = a.wrapping_add((b & c) | (!b & d)).wrapping_add(x[k]).rotate_left(3);
            d = d.wrapping_add((a & b) | (!a & c)).wrapping_add(x[k + 1]).rotate_left(7);
            c = c.wrapping_add((d & a) | (!d & b)).wrapping_add(x[k + 2]).rotate_left(11);
            b = b.wrapping_add((c & d) | (!c & a)).wrapping_add(x[k + 3]).rotate_left(19);
        }

        // Round 2: G(x,y,z) = majority, constant 0x5a827999, shifts 3/5/9/13.
        const K2: u32 = 0x5a82_7999;
        for k in 0..4 {
            a = a.wrapping_add((b & c) | (b & d) | (c & d)).wrapping_add(x[k]).wrapping_add(K2).rotate_left(3);
            d = d.wrapping_add((a & b) | (a & c) | (b & c)).wrapping_add(x[k + 4]).wrapping_add(K2).rotate_left(5);
            c = c.wrapping_add((d & a) | (d & b) | (a & b)).wrapping_add(x[k + 8]).wrapping_add(K2).rotate_left(9);
            b = b.wrapping_add((c & d) | (c & a) | (d & a)).wrapping_add(x[k + 12]).wrapping_add(K2).rotate_left(13);
        }

        // Round 3: H(x,y,z) = x ^ y ^ z, constant 0x6ed9eba1, shifts 3/9/11/15.
        const K3: u32 = 0x6ed9_eba1;
        for k in [0, 2, 1, 3] {
            a = a.wrapping_add(b ^ c ^ d).wrapping_add(x[k]).wrapping_add(K3).rotate_left(3);
            d = d.wrapping_add(a ^ b ^ c).wrapping_add(x[k + 8]).wrapping_add(K3).rotate_left(9);
            c = c.wrapping_add(d ^ a ^ b).wrapping_add(x[k + 4]).wrapping_add(K3).rotate_left(11);
            b = b.wrapping_add(c ^ d ^ a).wrapping_add(x[k + 12]).wrapping_add(K3).rotate_left(15);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}
