//! The user's answers about modules (C# `SimulatorConsentStore`, AP-EXT-18): per extension id and SHA-256 of the file,
//! Load or Don't load. Kept in `extension-modules.dat` in `%LocalAppData%\Apex` (or `APEX_SETTINGS_DIR`), never under
//! `%AppData%\Apex` where extensions are unpacked, and sealed with DPAPI for the current Windows user, so answers can't
//! be supplied by dropping a file. Read on first use. A missing, unreadable or unsealable file means nothing was
//! answered, so the user is asked again: the safe direction. The file is the C#'s, byte for byte in meaning: an answer
//! given in Apex 0.4.4 holds here.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ap_gdf::ci::eq_ignore_case;
use serde::{Deserialize, Serialize};

use super::api::ModuleBuild;

pub const FILE_NAME: &str = "extension-modules.dat";

/// Answers kept per extension: enough to switch between a few builds without being asked each time.
const KEPT_PER_EXTENSION: usize = 8;

/// Apex's own entropy: only this user, through Apex, makes a file that reads back.
const ENTROPY: &[u8] = b"Apex preview-module answers v1";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Entry {
    id: String,
    sha256: String,
    load: bool,
    file: String,
    size: Option<u64>,
    modified_utc: Option<String>,
    answered_utc: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Document {
    modules: Vec<Entry>,
}

/// The answers. `path` `None` keeps them in memory only (runs that keep no files).
#[derive(Debug)]
pub struct ConsentStore {
    path: Option<PathBuf>,
    entries: Option<Vec<Entry>>,
}

impl ConsentStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        ConsentStore { path, entries: None }
    }

    /// The user's own store in `local_folder` (`%LocalAppData%\Apex`, or `APEX_SETTINGS_DIR`); `None`: memory only.
    pub fn in_folder(local_folder: Option<&Path>) -> Self {
        ConsentStore::new(local_folder.map(|d| d.join(FILE_NAME)))
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn entries(&mut self) -> &mut Vec<Entry> {
        self.entries.get_or_insert_with(|| {
            let Some(path) = &self.path else { return Vec::new() };
            let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
            let Some(json) = crate::ffi::dpapi(&bytes, ENTROPY, false) else { return Vec::new() };
            match serde_json::from_slice::<Document>(&json) {
                Ok(doc) => doc.modules.into_iter().filter(|e| !e.id.is_empty() && e.sha256.len() == 64).collect(),
                // Unreadable: as if never answered. The next answer writes a good file over it.
                Err(_) => Vec::new(),
            }
        })
    }

    fn same(e: &Entry, id: &str, sha256: &str) -> bool {
        eq_ignore_case(&e.id, id) && eq_ignore_case(&e.sha256, sha256)
    }

    /// `Some(true)` (Load), `Some(false)` (Don't load), or `None` when this build hasn't been answered.
    pub fn answer_for(&mut self, id: &str, sha256: &str) -> Option<bool> {
        self.entries().iter().find(|e| Self::same(e, id, sha256)).map(|e| e.load)
    }

    /// The other build of this extension's module answered for most recently: the question then says what changed.
    pub fn last_other_build(&mut self, id: &str, sha256: &str) -> Option<ModuleBuild> {
        let mut others: Vec<&Entry> =
            self.entries().iter().filter(|e| eq_ignore_case(&e.id, id) && !eq_ignore_case(&e.sha256, sha256)).collect();
        others.sort_by_key(|e| std::cmp::Reverse(parse_time(&e.answered_utc).unwrap_or(UNIX_EPOCH)));
        others.first().map(|e| ModuleBuild {
            sha256: e.sha256.clone(),
            size: e.size,
            modified: e.modified_utc.as_deref().and_then(parse_time),
            answered: parse_time(&e.answered_utc).unwrap_or(UNIX_EPOCH),
        })
    }

    /// Remembers an answer given `now`, keeping the newest eight per extension, and writes the file.
    pub fn remember(
        &mut self,
        id: &str,
        sha256: &str,
        load: bool,
        file: &Path,
        (size, modified): (Option<u64>, Option<SystemTime>),
        now: SystemTime,
    ) {
        let entries = self.entries();
        entries.retain(|e| !Self::same(e, id, sha256));
        entries.push(Entry {
            id: id.to_owned(),
            sha256: sha256.to_ascii_lowercase(),
            load,
            file: file.to_string_lossy().into_owned(),
            size,
            modified_utc: modified.map(format_time),
            answered_utc: format_time(now),
        });
        let mut mine: Vec<(usize, SystemTime)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| eq_ignore_case(&e.id, id))
            .map(|(i, e)| (i, parse_time(&e.answered_utc).unwrap_or(UNIX_EPOCH)))
            .collect();
        // Newest first; a stable sort keeps equal times in file order, as LINQ's OrderByDescending does.
        mine.sort_by_key(|&(_, t)| std::cmp::Reverse(t));
        let mut drop: Vec<usize> = mine.iter().skip(KEPT_PER_EXTENSION).map(|&(i, _)| i).collect();
        drop.sort_unstable_by(|a, b| b.cmp(a));
        for i in drop {
            entries.remove(i);
        }
        self.write();
    }

    /// Drops the answer for this build, so the next ask asks the user again.
    pub fn forget(&mut self, id: &str, sha256: &str) {
        let entries = self.entries();
        let before = entries.len();
        entries.retain(|e| !Self::same(e, id, sha256));
        if entries.len() != before {
            self.write();
        }
    }

    /// Written whole and swapped in, so a crash mid-write leaves the old answers, never half a file. Not kept on
    /// failure: the answer still holds for this session.
    fn write(&mut self) {
        let Some(path) = self.path.clone() else { return };
        let doc = Document { modules: self.entries().clone() };
        let Ok(json) = serde_json::to_vec_pretty(&doc) else { return };
        let Some(sealed) = crate::ffi::dpapi(&json, ENTROPY, true) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut temp = path.clone().into_os_string();
        temp.push(".tmp");
        if std::fs::write(&temp, sealed).is_ok() {
            let _ = std::fs::rename(&temp, &path);
        }
    }
}

// ── Times as .NET writes a UTC DateTime ("2026-10-16T09:41:07.1234567Z") ─────────

const TICKS_PER_SECOND: u64 = 10_000_000;

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A time as .NET's JSON writer spells a UTC `DateTime`.
pub fn format_time(t: SystemTime) -> String {
    let since = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = since.as_secs();
    let ticks = u64::from(since.subsec_nanos()) / 100;
    let (y, mo, d) = civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    let mut s = format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60);
    if ticks > 0 {
        let frac = format!("{ticks:07}");
        s.push('.');
        s.push_str(frac.trim_end_matches('0'));
    }
    s.push('Z');
    s
}

/// Reads `yyyy-MM-ddTHH:mm:ss[.fffffff][Z|+00:00]` (UTC); `None` for anything else.
pub fn parse_time(s: &str) -> Option<SystemTime> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u64> {
        let part = s.get(r)?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, se) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &s[19..];
    let mut ticks = 0u64;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        let f = &frac[..digits];
        let padded = format!("{:0<7}", &f[..f.len().min(7)]);
        ticks = padded.parse().ok()?;
        rest = &frac[digits..];
    }
    if !(rest.is_empty() || rest == "Z" || rest == "+00:00") {
        return None;
    }
    let days = days_from_civil(i64::try_from(y).ok()?, u32::try_from(mo).ok()?, u32::try_from(d).ok()?);
    let secs = u64::try_from(days).ok()? * 86_400 + h * 3600 + mi * 60 + se;
    Some(UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_nanos(ticks * 100))
}

/// Ticks (100 ns) since the epoch, for comparing times as .NET does.
pub fn ticks(t: SystemTime) -> u64 {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    d.as_secs() * TICKS_PER_SECOND + u64::from(d.subsec_nanos()) / 100
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip_as_dotnet_writes_them() {
        let t = parse_time("2026-01-01T00:00:00Z").unwrap();
        assert_eq!(format_time(t), "2026-01-01T00:00:00Z");
        let t = parse_time("2026-10-16T09:41:07.1234567Z").unwrap();
        assert_eq!(format_time(t), "2026-10-16T09:41:07.1234567Z");
        assert_eq!(format_time(parse_time("2024-02-29T23:59:59.5").unwrap()), "2024-02-29T23:59:59.5Z");
        assert_eq!(parse_time("yesterday"), None);
    }

    #[test]
    fn memory_only_store_remembers_for_the_session() {
        let mut s = ConsentStore::new(None);
        let sha = "a".repeat(64);
        assert_eq!(s.answer_for("x", &sha), None);
        s.remember("x", &sha, true, Path::new("x.dll"), (Some(1), None), parse_time("2026-01-01T00:00:00Z").unwrap());
        assert_eq!(s.answer_for("X", &sha.to_uppercase()), Some(true));
        s.forget("x", &sha);
        assert_eq!(s.answer_for("x", &sha), None);
    }

    #[test]
    fn keeps_the_newest_eight_per_extension() {
        let mut s = ConsentStore::new(None);
        for i in 0..10u64 {
            let sha = format!("{i:064}");
            let now = UNIX_EPOCH + Duration::from_secs(1_000 + i);
            s.remember("x", &sha, true, Path::new("x.dll"), (None, None), now);
        }
        assert_eq!(s.answer_for("x", &format!("{:064}", 0)), None);
        assert_eq!(s.answer_for("x", &format!("{:064}", 1)), None);
        assert_eq!(s.answer_for("x", &format!("{:064}", 2)), Some(true));
        let last = s.last_other_build("x", &format!("{:064}", 9)).unwrap();
        assert_eq!(last.sha256, format!("{:064}", 8));
    }
}
