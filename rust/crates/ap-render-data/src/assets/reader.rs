//! A bounds-checked little-endian cursor over a decompressed cache payload (C# `ByteReader`). The cache pipeline's
//! (`io::ByteReader`) does the same job; this one stays private to the asset parsers because it reads a fixed string as
//! the C# one does (ASCII, a byte above 0x7f is `?`), where `io`'s reads Latin-1. Fold the two together once that
//! question is settled.

use super::error::{Result, invalid};

pub(crate) struct ByteReader<'a> {
    data: &'a [u8],
    label: &'a str,
    pos: usize,
}

impl<'a> ByteReader<'a> {
    pub fn new(data: &'a [u8], label: &'a str) -> Self {
        ByteReader { data, label, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        if count > self.remaining() {
            return Err(invalid(format!(
                "{}: read of {} bytes at 0x{:x} runs past the end (length {}).",
                self.label,
                count,
                self.pos,
                self.data.len()
            )));
        }
        let s = &self.data[self.pos..self.pos + count];
        self.pos += count;
        Ok(s)
    }

    pub fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn i32(&mut self) -> Result<i32> {
        self.u32().map(|v| v as i32)
    }

    pub fn f32(&mut self) -> Result<f32> {
        self.u32().map(f32::from_bits)
    }

    /// A u32 element count, sanity-checked against the bytes left.
    pub fn count(&mut self, element_size: usize) -> Result<usize> {
        let n = self.u32()?;
        if element_size > 0 && n as usize > self.remaining() / element_size {
            return Err(invalid(format!(
                "{}: count {} x {} B at 0x{:x} exceeds the remaining {} bytes.",
                self.label,
                n,
                element_size,
                self.pos - 4,
                self.remaining()
            )));
        }
        Ok(n as usize)
    }

    /// A fixed-size, NUL-padded ASCII string field (bytes above 0x7f read as `?`, as .NET's ASCII decoder does).
    pub fn fixed_string(&mut self, size: usize) -> Result<String> {
        let s = self.take(size)?;
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        Ok(s[..end].iter().map(|&b| if b < 0x80 { b as char } else { '?' }).collect())
    }

    pub fn bytes(&mut self, count: usize) -> Result<Vec<u8>> {
        self.take(count).map(<[u8]>::to_vec)
    }

    pub fn vec3(&mut self) -> Result<super::math::Vec3> {
        Ok(super::math::Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }

    pub fn quat(&mut self) -> Result<super::math::Quat> {
        Ok(super::math::Quat::new(self.f32()?, self.f32()?, self.f32()?, self.f32()?))
    }

    pub fn expect_end(&self) -> Result<()> {
        if self.pos != self.data.len() {
            return Err(invalid(format!(
                "{}: parsed {} of {} bytes; layout mismatch.",
                self.label,
                self.pos,
                self.data.len()
            )));
        }
        Ok(())
    }
}
