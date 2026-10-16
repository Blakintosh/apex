//! Bytes in and out of the ToolsGfx caches (C# `Apex.Render.Data.IO`): the bounds-checked little-endian reader every
//! cache parser walks, and the `*.lz4` container APE writes each cache file as (AP-DATA-44, AP-DATA-45).
//!
//! A cache file is `u32 uncompressedSize` followed by one raw LZ4 block, with no frame, magic or version (the version
//! is the folder name, `xmeshes\v39`). The block format is LZ4's own, so any conforming decoder yields APE's payload;
//! compressed bytes Apex writes need not equal APE's, only their payload does.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Why a cache or source file couldn't be read, or a conversion refused its input.
#[derive(Debug, thiserror::Error)]
pub enum DataError {
    /// The file system said no (missing file, locked, no access).
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    /// The bytes aren't what the format says (truncated, out of range, layout mismatch). The message names the file.
    #[error("{0}")]
    Invalid(String),
    /// A valid input APE refuses too (an autogen LOD, an unknown image type), or one this port can't handle.
    #[error("{0}")]
    Unsupported(String),
}

impl DataError {
    /// An [`DataError::Io`] for `path`.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        DataError::Io { path: path.into(), source }
    }
}

/// Shorthand for results of this crate's cache pipeline.
pub type DataResult<T> = Result<T, DataError>;

/// Reads a whole file, naming it in the error.
pub fn read_all(path: &Path) -> DataResult<Vec<u8>> {
    std::fs::read(path).map_err(|e| DataError::io(path, e))
}

/// A bounds-checked little-endian cursor over a decompressed cache payload (C# `ByteReader`). Every read past the end
/// is an [`DataError::Invalid`] naming the label and offset, never a panic.
#[derive(Debug, Clone)]
pub struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
    label: &'a str,
}

impl<'a> ByteReader<'a> {
    /// A reader at the start of `data`; `label` (usually the file path) prefixes every error.
    pub fn new(data: &'a [u8], label: &'a str) -> Self {
        ByteReader { data, pos: 0, label }
    }

    /// The offset of the next read.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Moves the cursor (a later read checks the bounds).
    pub fn set_position(&mut self, pos: usize) {
        self.pos = pos;
    }

    /// The whole payload's length.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Bytes left after the cursor (0 when it was moved past the end).
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// The whole payload.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    fn take(&mut self, count: usize) -> DataResult<&'a [u8]> {
        let end = self.pos.checked_add(count).filter(|&e| e <= self.data.len()).ok_or_else(|| {
            DataError::Invalid(format!(
                "{}: read of {count} bytes at 0x{:x} runs past the end (length {}).",
                self.label,
                self.pos,
                self.data.len()
            ))
        })?;
        let span = &self.data[self.pos..end];
        self.pos = end;
        Ok(span)
    }

    fn array<const N: usize>(&mut self) -> DataResult<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    pub fn u8(&mut self) -> DataResult<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> DataResult<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> DataResult<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub fn i32(&mut self) -> DataResult<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    pub fn f32(&mut self) -> DataResult<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    /// A u32 element count, rejected when `count × element_size` is more than the bytes left (so a damaged count
    /// can't size a huge allocation).
    pub fn count(&mut self, element_size: usize) -> DataResult<usize> {
        let n = self.u32()?;
        if element_size > 0 && u64::from(n) > (self.remaining() / element_size) as u64 {
            return Err(DataError::Invalid(format!(
                "{}: count {n} x {element_size} B at 0x{:x} exceeds the remaining {} bytes.",
                self.label,
                self.pos - 4,
                self.remaining()
            )));
        }
        Ok(n as usize)
    }

    /// A fixed-size, NUL-padded ASCII field (`char[128]` names): the text before the first NUL (see [`fixed_ascii`]).
    pub fn fixed_string(&mut self, size: usize) -> DataResult<String> {
        self.take(size).map(fixed_ascii)
    }

    /// The next `count` bytes.
    pub fn bytes(&mut self, count: usize) -> DataResult<&'a [u8]> {
        self.take(count)
    }

    /// `count` little-endian f32s.
    pub fn f32s(&mut self, count: usize) -> DataResult<Vec<f32>> {
        let bytes = self.take(count.checked_mul(4).ok_or_else(|| self.overflow())?)?;
        Ok(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }

    /// `count` little-endian u32s.
    pub fn u32s(&mut self, count: usize) -> DataResult<Vec<u32>> {
        let bytes = self.take(count.checked_mul(4).ok_or_else(|| self.overflow())?)?;
        Ok(bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }

    fn overflow(&self) -> DataError {
        DataError::Invalid(format!("{}: element count overflows at 0x{:x}.", self.label, self.pos))
    }

    pub fn skip(&mut self, count: usize) -> DataResult<()> {
        self.take(count).map(|_| ())
    }

    /// Fails unless every byte was consumed: a parser that stops short has the layout wrong.
    pub fn expect_end(&self) -> DataResult<()> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(DataError::Invalid(format!(
                "{}: parsed {} of {} bytes; layout mismatch.",
                self.label,
                self.pos,
                self.data.len()
            )))
        }
    }
}

/// The text of an ASCII byte run as C#'s `Encoding.ASCII` decodes it: a byte above 0x7F reads as `?`.
pub fn ascii_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| if b < 0x80 { char::from(b) } else { '?' }).collect()
}

/// A NUL-padded ASCII field: the text before the first NUL, or the whole field when it has none (C#
/// `ByteReader.FixedString`).
pub fn fixed_ascii(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    ascii_text(&field[..end])
}

/// Decompresses an in-memory cache container (C# `Lz4Container.Decompress`). `label` names the file in errors.
///
/// Refused: fewer than 4 bytes, a negative size, a header-only file that promises bytes (an APE write that was
/// interrupted), and a block that doesn't decode to exactly the stated size.
pub fn lz4_decompress(raw: &[u8], label: &str) -> DataResult<Vec<u8>> {
    let Some((head, block)) = raw.split_first_chunk::<4>() else {
        return Err(DataError::Invalid(format!("LZ4 container too short: {label}")));
    };
    let size = i32::from_le_bytes(*head);
    let Ok(size) = usize::try_from(size) else {
        return Err(DataError::Invalid(format!("LZ4 container has a negative size: {label}")));
    };
    if block.is_empty() && size > 0 {
        return Err(DataError::Invalid(format!(
            "Truncated cache file (header only, {size} bytes expected; an interrupted APE write): {label}"
        )));
    }
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; size];
    match lz4_flex::block::decompress_into(block, &mut out) {
        Ok(got) if got == size => Ok(out),
        Ok(got) => Err(DataError::Invalid(format!("LZ4 block decoded to {got} bytes, header says {size}: {label}"))),
        Err(e) => Err(DataError::Invalid(format!("LZ4 block does not decode to {size} bytes ({e}): {label}"))),
    }
}

/// Reads and decompresses a ToolsGfx cache file (C# `Lz4Container.ReadFile`).
pub fn lz4_read_file(path: &Path) -> DataResult<Vec<u8>> {
    let raw = read_all(path)?;
    lz4_decompress(&raw, &path.display().to_string())
}

/// The container form of `payload`: `u32 size` + one raw LZ4 block (C# `Lz4Container.Compress`).
///
/// # Errors
/// A payload of 2 GiB or more, which the `i32` size field can't hold.
pub fn lz4_compress(payload: &[u8]) -> DataResult<Vec<u8>> {
    let size = i32::try_from(payload.len())
        .map_err(|_| DataError::Unsupported(format!("A cache payload of {} bytes is too big for the container.", payload.len())))?;
    let block = lz4_flex::block::compress(payload);
    let mut out = Vec::with_capacity(4 + block.len());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&block);
    Ok(out)
}

/// Writes a container atomically: a temp file beside the target (`<path>.<pid>.<n>.tmp`), then a move over it, so a
/// crash never leaves a truncated entry a reader would take for a real one. Creates the folder.
pub fn lz4_write_file(path: &Path, payload: &[u8]) -> DataResult<()> {
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| DataError::io(dir, e))?;
    }
    let container = lz4_compress(payload)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.{}.tmp", std::process::id(), TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    if let Err(e) = std::fs::write(&tmp, &container) {
        let _ = std::fs::remove_file(&tmp);
        return Err(DataError::io(&tmp, e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        DataError::io(path, e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_44_lz4_container_round_trip_and_refusals() -> DataResult<()> {
        let payload: Vec<u8> = (0..5000u32).map(|i| (i % 7) as u8).collect();
        let c = lz4_compress(&payload)?;
        assert_eq!(&c[..4], &5000u32.to_le_bytes());
        assert_eq!(lz4_decompress(&c, "x")?, payload);
        assert_eq!(lz4_decompress(&0u32.to_le_bytes(), "x")?, Vec::<u8>::new());
        let err = |raw: &[u8]| lz4_decompress(raw, "f.lz4").err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err(&[1, 0, 0]).starts_with("LZ4 container too short"));
        assert!(err(&(-1i32).to_le_bytes()).contains("negative size"));
        assert!(err(&10u32.to_le_bytes()).contains("interrupted APE write"));
        let mut wrong = c.clone();
        wrong[..4].copy_from_slice(&4000u32.to_le_bytes());
        assert!(lz4_decompress(&wrong, "x").is_err());
        Ok(())
    }

    #[test]
    fn ap_data_44_atomic_write_leaves_no_temp_file() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let path = dir.path().join("a").join("b.lz4");
        lz4_write_file(&path, b"payload")?;
        lz4_write_file(&path, b"second")?;
        assert_eq!(lz4_read_file(&path)?, b"second");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap_or(dir.path()))
            .map_err(|e| DataError::io(dir.path(), e))?
            .filter_map(|e| e.ok().map(|e| e.file_name()))
            .collect();
        assert_eq!(names.len(), 1);
        Ok(())
    }

    #[test]
    fn ap_data_45_byte_reader_bounds() -> DataResult<()> {
        let data = [2, 0, 0, 0, b'a', b'b', 0, 9, 1, 2, 3];
        let mut r = ByteReader::new(&data, "t");
        assert_eq!(r.u32()?, 2);
        assert_eq!(r.fixed_string(4)?, "ab");
        assert!(r.expect_end().is_err());
        assert!(r.u32().is_err());
        let mut c = ByteReader::new(&[200, 0, 0, 0, 1, 2], "t");
        assert!(c.count(4).err().is_some_and(|e| e.to_string().contains("exceeds the remaining")));
        let mut ok = ByteReader::new(&[1, 0, 0, 0, 1, 2, 3, 4], "t");
        assert_eq!(ok.count(4)?, 1);
        ok.skip(4)?;
        ok.expect_end()
    }
}
