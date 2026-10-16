//! The ToolsGfx cache container (C# `Lz4Container`): every `*.lz4` under `share\assetconvert\ToolsGfx` is a
//! `u32 uncompressedSize` and one raw LZ4 block, with no frame header, magic or version.
//!
//! Consolidation: `io.rs` is the cache pipeline's home for this; this private copy keeps the shader cache working
//! before it lands, and should become a re-export of it.

use std::path::Path;

/// Reads and decompresses a cache file. `Err` holds why (a truncated file, a block that decodes short).
pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decompress(&raw, &path.display().to_string())
}

/// Decompresses an in-memory container.
pub(crate) fn decompress(raw: &[u8], label: &str) -> Result<Vec<u8>, String> {
    let Some(head) = raw.get(..4) else {
        return Err(format!("LZ4 container too short: {label}"));
    };
    let size = i32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let Ok(size) = usize::try_from(size) else {
        return Err(format!("LZ4 container has a negative size: {label}"));
    };
    if raw.len() == 4 && size > 0 {
        return Err(format!(
            "Truncated cache file (header only, {size} bytes expected; an interrupted APE write): {label}"
        ));
    }
    let mut out = vec![0u8; size];
    let got = lz4_flex::block::decompress_into(&raw[4..], &mut out).unwrap_or(usize::MAX);
    if got != size {
        let got = if got == usize::MAX { "nothing".to_owned() } else { format!("{got} bytes") };
        return Err(format!("LZ4 block decoded to {got}, header says {size}: {label}"));
    }
    Ok(out)
}

/// Compresses a payload into the container (`u32 size` and one raw LZ4 block).
pub(crate) fn compress(payload: &[u8]) -> Vec<u8> {
    let block = lz4_flex::block::compress(payload);
    let mut out = Vec::with_capacity(4 + block.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&block);
    out
}

/// Writes a container atomically (a temp file, then a rename over the target), so a crash never leaves a truncated
/// entry a reader would take for a real one.
pub(crate) fn write_file(path: &Path, payload: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_file_name(format!(
        "{}.{}.{:?}.tmp",
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&tmp, compress(payload))?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
