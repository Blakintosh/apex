//! File signatures, memoised (C# `CacheKeys.FileSignature` + `SignatureStore`, AP-DATA-47, AP-DATA-48).
//!
//! APE's `DataSignature` of a file is `MD4(u32le(0) || file bytes)`. Re-hashing a big source image on every start
//! costs more than a lookup, so APE keeps `filesignature.db`; Apex keeps `filesignatures.tsv` in its own cache root,
//! one appended line per signature of a file of at least [`PERSIST_MIN_BYTES`]:
//!
//! ```text
//! <hash, file-name form> \t <write time, .NET ticks> \t <size> \t <full path> \t <FNV-1a 32 of the first four fields, x8>
//! ```
//!
//! A line that doesn't parse or whose check doesn't match (a torn write from another process) is ignored, and the last
//! valid line for a path wins. The store is best effort: when the file can't be read or written, signatures are just
//! computed again. The format is shared with Apex 0.4.4, which may run beside this build.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{CacheHash, Md4};
use crate::io::{DataError, DataResult};

/// Files at least this big (1 MiB) have their signatures remembered across sessions.
pub const PERSIST_MIN_BYTES: u64 = 1 << 20;

/// .NET ticks (100 ns since 0001-01-01) at the Unix epoch.
const TICKS_AT_UNIX_EPOCH: i64 = 621_355_968_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    ticks: i64,
    size: u64,
    hash: CacheHash,
}

/// A signature memo: per process, and persistent when built with [`Signatures::persistent`]. Share one per cache
/// root; it is `Sync`.
#[derive(Debug, Default)]
pub struct Signatures {
    store: Option<PathBuf>,
    /// Lower-cased full path -> (full path as given, entry).
    memo: OnceLock<Mutex<HashMap<String, (String, Entry)>>>,
}

impl Signatures {
    /// A memo for this process only.
    pub fn in_memory() -> Self {
        Signatures::default()
    }

    /// A memo backed by `tsv` (normally `<Apex cache root>\filesignatures.tsv`), read on first use.
    pub fn persistent(tsv: impl Into<PathBuf>) -> Self {
        Signatures { store: Some(tsv.into()), memo: OnceLock::new() }
    }

    fn memo(&self) -> &Mutex<HashMap<String, (String, Entry)>> {
        self.memo.get_or_init(|| Mutex::new(self.store.as_deref().map(load).unwrap_or_default()))
    }

    /// APE's `DataSignature` of `path`: `MD4(u32le(0) || bytes)`, memoised by (full path, write time, size).
    pub fn file_signature(&self, path: &Path) -> DataResult<CacheHash> {
        let full = std::path::absolute(path).map_err(|e| DataError::io(path, e))?;
        let meta = std::fs::metadata(&full).map_err(|e| DataError::io(&full, e))?;
        if !meta.is_file() {
            return Err(DataError::io(&full, std::io::Error::from(std::io::ErrorKind::NotFound)));
        }
        let ticks = meta.modified().map(dotnet_ticks).unwrap_or(0);
        let size = meta.len();
        let full_text = full.to_string_lossy().into_owned();
        let key = full_text.to_lowercase();
        if let Ok(m) = self.memo().lock()
            && let Some((_, e)) = m.get(&key)
            && e.ticks == ticks
            && e.size == size
        {
            return Ok(e.hash);
        }
        let hash = file_signature_uncached(&full)?;
        let entry = Entry { ticks, size, hash };
        if let Ok(mut m) = self.memo().lock() {
            m.insert(key, (full_text.clone(), entry));
            // Appending under the lock keeps this process's lines whole; other processes append whole lines too.
            if size >= PERSIST_MIN_BYTES
                && let Some(store) = &self.store
            {
                append_line(store, &line(&full_text, entry));
            }
        }
        Ok(hash)
    }
}

/// `MD4(u32le(0) || bytes)` of a file, read in 1 MiB chunks, without the memo.
pub fn file_signature_uncached(path: &Path) -> DataResult<CacheHash> {
    let mut file = std::fs::File::open(path).map_err(|e| DataError::io(path, e))?;
    let mut md = Md4::new();
    md.append(&[0; 4]);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| DataError::io(path, e))?;
        if n == 0 {
            break;
        }
        md.append(&buf[..n]);
    }
    Ok(md.finish())
}

fn dotnet_ticks(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => TICKS_AT_UNIX_EPOCH + (d.as_nanos() / 100) as i64,
        Err(e) => TICKS_AT_UNIX_EPOCH - (e.duration().as_nanos() / 100) as i64,
    }
}

fn load(store: &Path) -> HashMap<String, (String, Entry)> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read(store) else {
        return map;
    };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.split(['\n', '\r']).filter(|l| !l.is_empty()).collect();
    for l in &lines {
        if let Some((path, e)) = parse(l) {
            map.insert(path.to_lowercase(), (path.to_string(), e));
        }
    }
    // Every re-signed file leaves its old line behind: rewrite once the stale ones dominate.
    if lines.len() > 1000 && lines.len() > 2 * map.len() {
        compact(store, &map);
    }
    map
}

fn compact(store: &Path, map: &HashMap<String, (String, Entry)>) {
    let mut tmp = store.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let body: String =
        map.values().filter(|(_, e)| e.size >= PERSIST_MIN_BYTES).map(|(path, e)| line(path, *e)).collect();
    if std::fs::write(&tmp, body).is_err() || std::fs::rename(&tmp, store).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn append_line(store: &Path, line: &str) {
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // One write per line in append mode, so concurrent writers interleave whole lines.
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(store) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn line(path: &str, e: Entry) -> String {
    let body = format!("{}\t{}\t{}\t{path}", e.hash.to_file_name(), e.ticks, e.size);
    let check = fnv1a_utf16(&body);
    format!("{body}\t{check:08x}\n")
}

fn parse(line: &str) -> Option<(&str, Entry)> {
    let f: Vec<&str> = line.split('\t').collect();
    let [hash, ticks, size, path, check] = f.as_slice() else {
        return None;
    };
    let check = u32::from_str_radix(check, 16).ok().filter(|_| !check.is_empty() && check.len() <= 8)?;
    if check != fnv1a_utf16(&line[..line.len() - f[4].len() - 1]) {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(ticks) || !digits(size) {
        return None;
    }
    let hash = CacheHash::parse_file_name(hash)?;
    Some((path, Entry { ticks: ticks.parse().ok()?, size: size.parse().ok()?, hash }))
}

/// FNV-1a 32 over the text's UTF-16 code units (as C# hashes a `string`).
fn fnv1a_utf16(s: &str) -> u32 {
    s.encode_utf16().fold(2_166_136_261u32, |h, c| (h ^ u32::from(c)).wrapping_mul(16_777_619))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_48_line_round_trip_and_damage() {
        let e = Entry { ticks: 638_000_000_000_000_000, size: 2 << 20, hash: Md4::hash(b"x") };
        let l = line("C:\\a\\é.tif", e);
        let parsed = parse(l.trim_end_matches('\n'));
        assert_eq!(parsed, Some(("C:\\a\\é.tif", e)));
        // A torn or edited line fails its check.
        assert_eq!(parse(&l.trim_end_matches('\n').replace("é", "e")), None);
        assert_eq!(parse("garbage"), None);
    }

    fn entry_for(i: u32) -> Entry {
        Entry { ticks: 638_000_000_000_000_000 + i64::from(i), size: PERSIST_MIN_BYTES + 1, hash: Md4::hash(&i.to_le_bytes()) }
    }

    fn write_store(tsv: &Path, text: &str) {
        std::fs::write(tsv, text).unwrap();
    }

    #[test]
    fn ap_data_48_the_last_valid_line_for_a_path_wins() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let tsv = dir.path().join("filesignatures.tsv");
        let path = "C:\\art\\rock_c.png";
        let (first, last) = (entry_for(1), entry_for(2));
        // A torn line (its ticks changed under its check) comes after the good ones and is ignored.
        let torn = line(path, entry_for(3)).replacen("638000000000000003", "638000000000000004", 1);
        write_store(&tsv, &format!("{}{}{torn}", line(path, first), line(path, last)));
        let s = Signatures::persistent(&tsv);
        let memo = s.memo().lock().unwrap();
        assert_eq!(memo.get(&path.to_lowercase()).map(|(_, e)| *e), Some(last));
        Ok(())
    }

    #[test]
    fn ap_data_48_the_store_compacts_past_1000_lines_and_twice_the_live_entries() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let tsv = dir.path().join("filesignatures.tsv");
        let count_lines = || std::fs::read_to_string(&tsv).unwrap().lines().count();

        // 1001 lines for one live path: rewritten to its last line when loaded.
        let mut text = String::new();
        for i in 0..1001 {
            text.push_str(&line("C:\\a\\one.tif", entry_for(i)));
        }
        write_store(&tsv, &text);
        drop(Signatures::persistent(&tsv).memo().lock().unwrap());
        assert_eq!(count_lines(), 1);
        assert!(std::fs::read_to_string(&tsv).unwrap().contains(&entry_for(1000).hash.to_file_name()));

        // Exactly 1000 lines is not past the limit.
        text.clear();
        for i in 0..1000 {
            text.push_str(&line("C:\\a\\one.tif", entry_for(i)));
        }
        write_store(&tsv, &text);
        drop(Signatures::persistent(&tsv).memo().lock().unwrap());
        assert_eq!(count_lines(), 1000);

        // 1001 lines over 600 live paths: not more than twice the live entries, so kept as they are.
        text.clear();
        for i in 0..1001u32 {
            text.push_str(&line(&format!("C:\\a\\f{}.tif", i % 600), entry_for(i)));
        }
        write_store(&tsv, &text);
        drop(Signatures::persistent(&tsv).memo().lock().unwrap());
        assert_eq!(count_lines(), 1001);
        Ok(())
    }

    #[test]
    fn ap_data_48_store_persists_big_files_only() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let big = dir.path().join("big.bin");
        let small = dir.path().join("small.bin");
        std::fs::write(&big, vec![7u8; (PERSIST_MIN_BYTES + 3) as usize]).map_err(|e| DataError::io(&big, e))?;
        std::fs::write(&small, b"abc").map_err(|e| DataError::io(&small, e))?;
        let tsv = dir.path().join("filesignatures.tsv");
        let s = Signatures::persistent(&tsv);
        let hb = s.file_signature(&big)?;
        let hs = s.file_signature(&small)?;
        assert_eq!(hs, Md4::hash(b"\0\0\0\0abc"));
        let text = std::fs::read_to_string(&tsv).map_err(|e| DataError::io(&tsv, e))?;
        assert_eq!(text.lines().count(), 1);
        assert!(text.starts_with(&hb.to_file_name()));
        // A new process reads it back.
        let again = Signatures::persistent(&tsv);
        assert_eq!(again.memo().lock().map(|m| m.len()).unwrap_or(0), 1);
        assert_eq!(again.file_signature(&big)?, hb);
        Ok(())
    }
}
