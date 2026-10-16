//! Errors of the asset layer and the seam to the cache pipeline. The error type is the cache pipeline's (`io`), so a
//! converter's failure and a parser's travel the same way.

use std::path::Path;

pub use crate::io::DataError;
pub use crate::io::DataResult as Result;

/// A layout error with the C# `InvalidDataException` text.
pub(crate) fn invalid(message: impl Into<String>) -> DataError {
    DataError::Invalid(message.into())
}

/// Reads a ToolsGfx cache file and hands back its decompressed payload (C# `Lz4Container.ReadFile`). `Lz4Files` is the
/// real one; a closure `Fn(&Path) -> Result<Vec<u8>>` is one too (for a test, or a payload already in memory).
pub trait PayloadReader {
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>>;
}

impl<F> PayloadReader for F
where
    F: Fn(&Path) -> Result<Vec<u8>>,
{
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>> {
        self(path)
    }
}

/// `*.lz4` files read from disk: `u32 size` + one raw LZ4 block (`io::lz4_read_file`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Lz4Files;

impl PayloadReader for Lz4Files {
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>> {
        crate::io::lz4_read_file(path)
    }
}
