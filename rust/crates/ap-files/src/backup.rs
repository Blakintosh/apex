//! The version of each GDT from before every save, outside the install (C# `BackupStore`): one folder per file
//! under the backup root (`%LOCALAPPDATA%\Apex\backups`, or `APEX_BACKUP_DIR`), newest [`DEFAULT_KEEP`] kept. Any save
//! can be undone this way, even after Apex has closed.
//!
//! A backup of `D:\x\foo.gdt` is `<root>\foo-<xxh64 of the lower-cased full path, 16 hex digits>\
//! yyyyMMdd-HHmmss-fffffff.gdt` (UTC; `-2`, `-3`... after the stamp when two backups share a tick), next to a
//! `source.txt` that names the file. A `.gdtx` sidecar keeps its extension, in the folder name and the backups.
//!
//! Pruning and listing order backups newest first by the stamp in the name, then by the clash number (a name with no
//! suffix is number 1). Fixed from 0.4.4, which sorted whole file names ordinally: `-` (0x2D) is below `.` (0x2E), so
//! `<stamp>-2.gdt` read as older than `<stamp>.gdt`, and the wrong backup was pruned or restored. The file names are
//! unchanged, so folders C# wrote read correctly. A name that is not a stamp sorts by its text, as before.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use xxhash_rust::xxh64::xxh64;

use crate::guard::{WriteGuard, WriteOutsideRoot};
use crate::text::{file_name, full_path};

/// How many backups of one file are kept.
pub const DEFAULT_KEEP: usize = 10;

/// The extension of a per-GDT extension sidecar, which keeps it in its backups.
pub const SIDECAR_EXTENSION: &str = ".gdtx";

/// Why a backup could not be stored.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The write guard refused a path; nothing was written there.
    #[error(transparent)]
    Guard(#[from] WriteOutsideRoot),
    /// The disk said no.
    #[error("backup failed: {0}")]
    Io(#[from] std::io::Error),
}

/// A backup folder root, how many backups it keeps per file, and the write guard every write passes.
#[derive(Debug, Clone)]
pub struct BackupStore {
    root: PathBuf,
    keep: usize,
    guard: WriteGuard,
}

impl BackupStore {
    /// A store under `root` keeping the newest `keep` backups of each file (use [`DEFAULT_KEEP`]).
    #[must_use]
    pub fn new(root: impl Into<PathBuf>, keep: usize, guard: WriteGuard) -> Self {
        Self { root: root.into(), keep, guard }
    }

    /// The backup root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// How many backups of one file are kept.
    #[must_use]
    pub fn keep(&self) -> usize {
        self.keep
    }

    /// The write guard every write to the store passes (and the save path, which takes it from here).
    #[must_use]
    pub fn guard(&self) -> &WriteGuard {
        &self.guard
    }

    /// The default backup root: `backup_dir` (`APEX_BACKUP_DIR`) when set and not empty, else
    /// `<local_app_data>\Apex\backups`. The caller reads both from the environment; `None` without either.
    #[must_use]
    pub fn default_root(backup_dir: Option<&str>, local_app_data: Option<&Path>) -> Option<PathBuf> {
        Self::default_root_named(backup_dir, local_app_data, crate::settings::APP_FOLDER)
    }

    /// [`BackupStore::default_root`] with the default folder named `app_folder` (`Apex` or `Apex-dev`).
    #[must_use]
    pub fn default_root_named(backup_dir: Option<&str>, local_app_data: Option<&Path>, app_folder: &str) -> Option<PathBuf> {
        match backup_dir.filter(|d| !d.is_empty()) {
            Some(dir) => Some(PathBuf::from(dir)),
            None => local_app_data.map(|base| base.join(app_folder).join("backups")),
        }
    }

    /// The folder holding `gdt_path`'s backups: its file name plus a hash of its full path (a `.gdtx` keeps its
    /// extension in the name, so it isn't mistaken for its GDT's folder).
    #[must_use]
    pub fn folder_for(&self, gdt_path: &Path) -> PathBuf {
        let full = absolute_text(gdt_path);
        let hash = xxh64(full.to_lowercase().as_bytes(), 0);
        let name = if is_sidecar(&full) {
            file_name(Path::new(&full))
        } else {
            Path::new(&full).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        };
        self.root.join(format!("{name}-{hash:016x}"))
    }

    /// Writes `bytes` as the newest backup of `gdt_path`, flushed to disk, records its source, and prunes old ones.
    /// `now` stamps the file name (UTC). Returns the backup's path.
    ///
    /// # Errors
    /// [`StoreError::Guard`] when the backup folder or file is outside `APEX_WRITE_ROOT`; [`StoreError::Io`] when the
    /// disk fails. A backup that cannot be pruned is left for the next save.
    pub fn store(&self, gdt_path: &Path, bytes: &[u8], now: SystemTime) -> Result<PathBuf, StoreError> {
        let folder = self.folder_for(gdt_path);
        self.guard.check(&folder.join("x"))?;
        fs::create_dir_all(&folder)?;
        let stamp = utc_stamp(now);
        let ext = extension_of(gdt_path);
        let mut path = folder.join(format!("{stamp}{ext}"));
        let mut n = 2;
        while path.exists() {
            path = folder.join(format!("{stamp}-{n}{ext}"));
            n += 1;
        }
        self.guard.check(&path)?;
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::write(folder.join("source.txt"), absolute_text(gdt_path))?;
        self.prune(&folder, ext)?;
        Ok(path)
    }

    /// `gdt_path`'s backups, newest first (by file name, ordinally).
    #[must_use]
    pub fn list(&self, gdt_path: &Path) -> Vec<PathBuf> {
        let folder = self.folder_for(gdt_path);
        newest_first(&folder, extension_of(gdt_path))
    }

    /// The newest backup of `gdt_path` with its bytes and when it was written, for Restore previous version
    /// (AP-SAVE-19); `Ok(None)` when there is none.
    ///
    /// # Errors
    /// The newest backup exists but can't be read.
    pub fn read_newest(&self, gdt_path: &Path) -> std::io::Result<Option<NewestBackup>> {
        let Some(path) = self.list(gdt_path).into_iter().next() else { return Ok(None) };
        let bytes = fs::read(&path)?;
        let written = fs::metadata(&path)?.modified()?;
        Ok(Some(NewestBackup { path, bytes, written }))
    }

    fn prune(&self, folder: &Path, ext: &str) -> Result<(), StoreError> {
        for old in newest_first(folder, ext).into_iter().skip(self.keep) {
            self.guard.check(&old)?;
            // Left for the next save to prune when it can't go now.
            let _kept = fs::remove_file(&old);
        }
        Ok(())
    }
}

/// A file's newest backup, read.
#[derive(Clone, Debug)]
pub struct NewestBackup {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    /// When the backup was written (the save before it), for "before the save at HH:mm".
    pub written: SystemTime,
}

impl NewestBackup {
    /// `HH:mm` of [`NewestBackup::written`] in the machine's time zone (C# `{when:HH:mm}` of `GetLastWriteTime`).
    #[must_use]
    pub fn written_hh_mm(&self) -> String {
        chrono::DateTime::<chrono::Local>::from(self.written).format("%H:%M").to_string()
    }
}

/// `Path.GetFullPath` as text (the path as given when it can't be resolved).
fn absolute_text(path: &Path) -> String {
    full_path(&path.to_string_lossy()).unwrap_or_else(|| path.to_path_buf()).to_string_lossy().into_owned()
}

fn is_sidecar(path: &str) -> bool {
    let (path, ext) = (path.as_bytes(), SIDECAR_EXTENSION.as_bytes());
    path.len() >= ext.len() && path[path.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

/// A backup has its source's extension, so a copy taken by hand opens as what it is.
fn extension_of(path: &Path) -> &'static str {
    if is_sidecar(&path.to_string_lossy()) { SIDECAR_EXTENSION } else { ".gdt" }
}

/// The sort key of a backup's file name: its stamp (fixed-width digits, so text order is time order) and clash number.
/// A name that isn't `<stamp>[-<n>]<ext>` has its whole stem as the stamp and number 1.
fn backup_key(name: &str, ext: &str) -> (Vec<u16>, u64) {
    let stem = &name[..name.len() - ext.len()];
    let shape_ok = |s: &str| {
        let b = s.as_bytes();
        b.len() == 23
            && b.iter().enumerate().all(|(i, c)| if i == 8 || i == 15 { *c == b'-' } else { c.is_ascii_digit() })
    };
    if let Some((stamp, rest)) = stem.split_at_checked(23)
        && shape_ok(stamp)
    {
        if rest.is_empty() {
            return (stamp.encode_utf16().collect(), 1);
        }
        if let Some(n) = rest.strip_prefix('-').filter(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())) {
            return (stamp.encode_utf16().collect(), n.parse().unwrap_or(u64::MAX));
        }
    }
    (stem.encode_utf16().collect(), 1)
}

/// The files of `folder` ending in `ext` (any case), newest first (stamp, then clash number).
fn newest_first(folder: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let ends_with_ext = |name: &str| {
        let (name, ext) = (name.as_bytes(), ext.as_bytes());
        name.len() >= ext.len() && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
    };
    let mut files: Vec<((Vec<u16>, u64), PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| ends_with_ext(&e.file_name().to_string_lossy()))
        .map(|e| (backup_key(&e.file_name().to_string_lossy(), ext), e.path()))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|(_, path)| path).collect()
}

/// `yyyyMMdd-HHmmss-fffffff` in UTC: the date and time, then the 100 ns ticks of the second. A time before 1970
/// reads as 1970.
fn utc_stamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = since.as_secs();
    let ticks = since.subsec_nanos() / 100;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}-{ticks:07}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The proleptic Gregorian date of a day count since 1970-01-01 (Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64, ticks: u32) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_nanos(u64::from(ticks) * 100)
    }

    fn store_in(root: &Path, keep: usize) -> BackupStore {
        BackupStore::new(root, keep, WriteGuard::new(Some(&root.to_string_lossy())))
    }

    fn tmp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::normalize(&dir.path().to_string_lossy()).unwrap();
        (dir, path)
    }

    #[test]
    fn the_stamp_is_utc_with_seven_digit_ticks() {
        assert_eq!(utc_stamp(UNIX_EPOCH), "19700101-000000-0000000");
        // 2024-02-29 13:45:07 UTC, 1234567 ticks (a leap day).
        assert_eq!(utc_stamp(at(1_709_214_307, 1_234_567)), "20240229-134507-1234567");
        assert_eq!(utc_stamp(at(4_102_444_799, 9_999_999)), "20991231-235959-9999999");
    }

    #[test]
    fn the_folder_is_the_stem_plus_the_hash_of_the_lower_cased_full_path() {
        let store = BackupStore::new(r"C:\b", DEFAULT_KEEP, WriteGuard::default());
        let upper = store.folder_for(Path::new(r"D:\Games\BO3\source_data\Foo.GDT"));
        let lower = store.folder_for(Path::new(r"d:\games\bo3\source_data\foo.gdt"));
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        // The stem keeps its case; the hash doesn't depend on it.
        assert!(name(&upper).starts_with("Foo-"));
        assert_eq!(name(&upper)[3..], name(&lower)[3..]);
        let hash = xxh64(br"d:\games\bo3\source_data\foo.gdt", 0);
        assert_eq!(name(&lower), format!("foo-{hash:016x}"));
        assert_eq!(upper.parent(), Some(Path::new(r"C:\b")));
        // A sidecar keeps its extension, and so is never mistaken for its GDT's folder.
        let sidecar = store.folder_for(Path::new(r"D:\Games\foo.gdtx"));
        assert!(name(&sidecar).starts_with("foo.gdtx-"));
        assert!(name(&store.folder_for(Path::new(r"D:\Games\foo.gdt"))).starts_with("foo-"));
    }

    #[test]
    fn xxhash_matches_the_known_vectors() {
        // The empty input and a short string, from the xxHash reference.
        assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxh64(b"a", 0), 0xD24E_C4F1_A98C_6E5B);
    }

    #[test]
    fn default_root_prefers_the_override() {
        assert_eq!(BackupStore::default_root(Some(r"E:\bk"), Some(Path::new(r"C:\L"))), Some(PathBuf::from(r"E:\bk")));
        assert_eq!(
            BackupStore::default_root_named(Some(""), Some(Path::new(r"C:\L")), "Apex"),
            Some(PathBuf::from(r"C:\L\Apex\backups"))
        );
        assert_eq!(BackupStore::default_root(None, None), None);
        let local = Some(Path::new(r"C:\L"));
        assert_eq!(BackupStore::default_root_named(None, local, "Apex"), Some(PathBuf::from(r"C:\L\Apex\backups")));
        assert_eq!(BackupStore::default_root_named(None, local, "Apex-dev"), Some(PathBuf::from(r"C:\L\Apex-dev\backups")));
        assert_eq!(BackupStore::default_root(None, local), BackupStore::default_root_named(None, local, "Apex-dev"));
        assert_eq!(BackupStore::default_root_named(Some(r"E:\bk"), local, "Apex"), Some(PathBuf::from(r"E:\bk")));
    }

    #[test]
    fn a_backup_holds_the_bytes_and_names_its_source() {
        let (_g, root) = tmp();
        let store = store_in(&root, DEFAULT_KEEP);
        let source = root.join("src").join("Foo.gdt");
        let path = store.store(&source, b"old bytes", at(1_709_214_307, 5)).unwrap();
        assert_eq!(path.file_name().unwrap().to_string_lossy(), "20240229-134507-0000005.gdt");
        assert_eq!(fs::read(&path).unwrap(), b"old bytes");
        let folder = store.folder_for(&source);
        assert_eq!(path.parent(), Some(folder.as_path()));
        assert_eq!(fs::read_to_string(folder.join("source.txt")).unwrap(), source.to_string_lossy());
        assert_eq!(store.list(&source), vec![path]);
    }

    #[test]
    fn a_clash_gets_a_numbered_suffix_and_a_sidecar_keeps_its_extension() {
        let (_g, root) = tmp();
        let store = store_in(&root, DEFAULT_KEEP);
        let source = root.join("a.gdt");
        let first = store.store(&source, b"1", at(100, 1)).unwrap();
        let second = store.store(&source, b"2", at(100, 1)).unwrap();
        let third = store.store(&source, b"3", at(100, 1)).unwrap();
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(&first), "19700101-000140-0000001.gdt");
        assert_eq!(name(&second), "19700101-000140-0000001-2.gdt");
        assert_eq!(name(&third), "19700101-000140-0000001-3.gdt");
        let sidecar = store.store(&root.join("a.gdtx"), b"x", at(100, 1)).unwrap();
        assert_eq!(name(&sidecar), "19700101-000140-0000001.gdtx");
        assert!(store.list(&root.join("a.gdtx")).len() == 1 && store.list(&source).len() == 3);
    }

    #[test]
    fn only_the_newest_ten_are_kept() {
        let (_g, root) = tmp();
        let store = store_in(&root, DEFAULT_KEEP);
        let source = root.join("a.gdt");
        for i in 0..13u64 {
            store.store(&source, format!("v{i}").as_bytes(), at(1_000 + i, 0)).unwrap();
        }
        let kept = store.list(&source);
        assert_eq!(kept.len(), 10);
        // Newest first, and the three oldest are gone.
        assert_eq!(fs::read(&kept[0]).unwrap(), b"v12");
        assert_eq!(fs::read(&kept[9]).unwrap(), b"v3");
        assert!(store.folder_for(&source).join("source.txt").is_file());
    }

    #[test]
    fn ap_files_fix_same_tick_backups_sort_newest_first() {
        let (_g, root) = tmp();
        let store = store_in(&root, 2);
        let source = root.join("a.gdt");
        // Three backups in one tick: `<stamp>.gdt`, `-2`, `-3`. The newest is the last stored, and with two kept the
        // first one stored is the one pruned (0.4.4 pruned `-2`, because '-' sorts below '.').
        for v in ["1", "2", "3"] {
            store.store(&source, v.as_bytes(), at(100, 1)).unwrap();
        }
        let kept: Vec<_> = store.list(&source).iter().map(|p| fs::read_to_string(p).unwrap()).collect();
        assert_eq!(kept, ["3", "2"]);
    }

    #[test]
    fn ap_files_fix_backup_order_is_stamp_then_numeric_suffix() {
        let (_g, root) = tmp();
        let store = store_in(&root, 50);
        let source = root.join("a.gdt");
        let folder = store.folder_for(&source);
        fs::create_dir_all(&folder).unwrap();
        let names = [
            "19700101-000140-0000001.gdt",
            "19700101-000140-0000001-2.gdt",
            "19700101-000140-0000001-10.gdt",
            "19700101-000140-0000001-9.gdt",
            "19700101-000140-0000002.gdt",
            "19700101-000139-9999999-3.gdt",
        ];
        for n in names {
            fs::write(folder.join(n), n).unwrap();
        }
        let listed: Vec<_> =
            store.list(&source).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(
            listed,
            [
                "19700101-000140-0000002.gdt",
                "19700101-000140-0000001-10.gdt",
                "19700101-000140-0000001-9.gdt",
                "19700101-000140-0000001-2.gdt",
                "19700101-000140-0000001.gdt",
                "19700101-000139-9999999-3.gdt",
            ]
        );
    }

    #[test]
    fn the_write_guard_stops_a_backup_outside_its_root() {
        let (_g, root) = tmp();
        let (_other, elsewhere) = tmp();
        let store = BackupStore::new(&root, DEFAULT_KEEP, WriteGuard::new(Some(&elsewhere.to_string_lossy())));
        let err = store.store(&root.join("a.gdt"), b"x", at(1, 0)).unwrap_err();
        assert!(matches!(err, StoreError::Guard(_)));
        assert!(fs::read_dir(&root).unwrap().next().is_none(), "nothing may be created");
    }
}
