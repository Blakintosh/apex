//! Create local copy for a stock sound (AP-SND-24..28): the bank's FLAC streams go to `sound_assets\stock\<zone>\`
//! (Ultrasound takes `.flac` as a source) and one soundalias row per variant goes into a CSV the user picks. Only the
//! four columns a row needs are written (Name, Storage, FileSpec, Looping) plus Bus; the bank's mix settings (volume,
//! distance, pan, ducks) are not part of what the helper reads, so they stay the CSV's defaults. An existing CSV keeps
//! every byte it has: the rows are appended in its own columns and line ending. [`undo`] takes back exactly what was
//! written.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::backend::{ProgressHandler, SoundExportRequest, StockBackend, StockProgress};
use crate::error::StockError;
use crate::sound_csv::{read_csv, text_of};
use crate::sync::CancelToken;

/// The CSV a copy creates when the user picks none.
pub const NEW_FILE_NAME: &str = "stock_sounds.csv";
/// The bus every copied row plays on.
pub const DEFAULT_BUS: &str = "bus_fx";
const NEW_HEADER: [&str; 5] = ["Name", "Storage", "FileSpec", "Looping", "Bus"];
const REQUIRED: [&str; 4] = ["Name", "Storage", "FileSpec", "Looping"];

/// What one copy of a stock sound writes: the audio files and the alias rows that play them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundCopyPlan {
    pub alias: String,
    pub zone: String,
    /// "loaded" or "streamed" (what the alias's Storage column says).
    pub storage: String,
    pub looping: bool,
    /// The variants (0-based) to copy; each becomes a file and a row of the same alias name.
    pub variants: Vec<i32>,
    /// Where sound_assets is; the audio goes to `stock\<zone>` under it.
    pub sound_assets_dir: PathBuf,
    /// The soundalias CSV the rows go into (created when it is not there).
    pub csv_path: PathBuf,
}

impl StockSoundCopyPlan {
    /// `stock\<zone>`, relative to sound_assets.
    pub fn folder_relative(&self) -> String {
        format!("stock\\{}", safe_name(&self.zone))
    }

    /// The file of a variant, relative to sound_assets: also what the row's FileSpec says.
    pub fn file_spec(&self, variant: i32) -> String {
        format!("{}\\{}", self.folder_relative(), self.file_name(variant))
    }

    pub fn file_name(&self, variant: i32) -> String {
        let suffix = if self.variants.len() > 1 { format!("_{variant:02}") } else { String::new() };
        format!("{}{suffix}.flac", safe_name(&self.alias))
    }

    pub fn full_path(&self, variant: i32) -> PathBuf {
        self.sound_assets_dir.join(self.file_spec(variant))
    }
}

/// A name as a file name: letters, digits, `_` and `-`; anything else (a path separator among it) becomes `_`.
pub fn safe_name(name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if safe.is_empty() { "_".to_owned() } else { safe }
}

/// Everything a copy did, enough for [`undo`] to take it back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockSoundCopyResult {
    pub files: Vec<PathBuf>,
    pub dirs_created: Vec<PathBuf>,
    pub csv_path: PathBuf,
    pub csv_created: bool,
    /// The bytes appended to the CSV (the whole file when it was created).
    pub appended: Vec<u8>,
    pub rows: Vec<String>,
    pub bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundUndoResult {
    pub files_removed: usize,
    pub dirs_removed: usize,
    pub rows_removed: bool,
    pub csv_deleted: bool,
    pub kept: Vec<String>,
}

/// Why a copy failed.
#[derive(Debug, thiserror::Error)]
pub enum SoundCopyError {
    /// A check or the helper's output refused it; the words are for the dialog.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Stock(#[from] StockError),
    #[error("{0}")]
    Io(String),
}

/// Mapped from the bank's storage word to the Storage column (primed sounds stream; unknown ones load).
pub fn storage_column(storage: &str) -> &'static str {
    if matches!(storage, "streamed" | "primed") { "streamed" } else { "loaded" }
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ── Checking ─────────────────────────────────────────────────────────────

/// The reasons a copy can't be made (empty when it can): an alias the CSV defines already, a file in the way, a CSV
/// that isn't one.
pub fn problems(plan: &StockSoundCopyPlan) -> Vec<String> {
    let mut problems = Vec::new();
    if plan.variants.is_empty() {
        problems.push("There is no variant to copy.".to_owned());
    }
    let mut distinct = plan.variants.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if plan.variants.iter().any(|v| *v < 0) || distinct.len() != plan.variants.len() {
        problems.push("The variants to copy are not valid.".to_owned());
    }
    if !plan.csv_path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) {
        problems.push("The alias file has to be a .csv.".to_owned());
    }
    let csv_name = file_name_of(&plan.csv_path);
    if plan.csv_path.is_file() {
        match fs::read(&plan.csv_path) {
            Ok(bytes) => {
                let (header, rows) = read_csv(&text_of(&bytes));
                let missing: Vec<&str> = REQUIRED.iter().copied().filter(|c| index_of(&header, c).is_none()).collect();
                if header.is_empty() || !missing.is_empty() {
                    let named = if missing.is_empty() { REQUIRED.to_vec() } else { missing };
                    problems.push(format!("{csv_name} isn't a soundalias file: it has no {} column.", named.join(", ")));
                } else if let Some(name) = index_of(&header, "Name")
                    && rows.iter().any(|r| r.len() > name && r[name].eq_ignore_ascii_case(&plan.alias))
                {
                    problems.push(format!("{csv_name} already defines {}.", plan.alias));
                }
            }
            Err(e) => problems.push(format!("{csv_name} can't be read: {e}")),
        }
    }
    for v in &plan.variants {
        if plan.full_path(*v).is_file() {
            problems.push(format!("{} already exists in sound_assets.", plan.file_spec(*v)));
        }
    }
    problems
}

/// The rows a copy would add, as they are written (the dialog shows them before anything is).
pub fn preview_rows(plan: &StockSoundCopyPlan) -> Vec<String> {
    let header = if plan.csv_path.is_file() { try_header(&plan.csv_path) } else { None };
    let header = header.unwrap_or_else(|| NEW_HEADER.iter().map(|s| (*s).to_owned()).collect());
    plan.variants.iter().map(|v| row(plan, *v, &header)).collect()
}

// ── Writing ──────────────────────────────────────────────────────────────

/// Writes the audio (one `sound_export` per variant, straight into sound_assets) and then the rows. A failure takes
/// back what this call had written. Nothing is overwritten: [`problems`] is checked first.
pub fn copy(
    backend: &dyn StockBackend,
    plan: &StockSoundCopyPlan,
    progress: Option<&ProgressHandler>,
    cancel: &CancelToken,
) -> Result<StockSoundCopyResult, SoundCopyError> {
    if let Some(first) = problems(plan).into_iter().next() {
        return Err(SoundCopyError::Refused(first));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    match write_all(backend, plan, progress, cancel, &mut files, &mut dirs) {
        Ok(result) => Ok(result),
        Err(e) => {
            remove(&files, &dirs);
            Err(e)
        }
    }
}

fn write_all(
    backend: &dyn StockBackend,
    plan: &StockSoundCopyPlan,
    progress: Option<&ProgressHandler>,
    cancel: &CancelToken,
    files: &mut Vec<PathBuf>,
    dirs: &mut Vec<PathBuf>,
) -> Result<StockSoundCopyResult, SoundCopyError> {
    let report = |what: String, done: usize, total: usize| {
        if let Some(p) = progress {
            p(StockProgress { what, done: i32::try_from(done).unwrap_or(i32::MAX), total: i32::try_from(total).unwrap_or(i32::MAX) });
        }
    };
    let total = plan.variants.len();
    let folder = plan.sound_assets_dir.join(plan.folder_relative());
    for dir in missing_dirs(&folder).into_iter().rev() {
        fs::create_dir(&dir).map_err(|e| SoundCopyError::Io(e.to_string()))?;
        dirs.push(dir);
    }
    let mut bytes = 0i64;
    for (done, variant) in plan.variants.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(StockError::Cancelled.into());
        }
        report(format!("{}{}", plan.file_name(*variant), if *variant > 0 { " (reading the zone)" } else { "" }), done, total);
        let path = plan.full_path(*variant);
        // problems() saw no file here, so whatever is at the path after a failure is this copy's half-written file.
        files.push(path.clone());
        let export = backend.sound_export(
            &SoundExportRequest {
                name: plan.alias.clone(),
                zone: Some(plan.zone.clone()),
                variant: *variant,
                format: "flac".to_owned(),
                out_path: path.to_string_lossy().into_owned(),
            },
            cancel,
        )?;
        let Ok(meta) = fs::metadata(&path) else {
            return Err(SoundCopyError::Refused(format!("The helper did not write {}.", plan.file_name(*variant))));
        };
        bytes += if export.bytes > 0 { export.bytes } else { i64::try_from(meta.len()).unwrap_or(i64::MAX) };
    }
    report("Adding the alias rows".to_owned(), total, total);
    let (appended, rows, created) = append_rows(plan)?;
    Ok(StockSoundCopyResult {
        files: files.clone(),
        dirs_created: dirs.clone(),
        csv_path: plan.csv_path.clone(),
        csv_created: created,
        appended,
        rows,
        bytes,
    })
}

fn append_rows(plan: &StockSoundCopyPlan) -> Result<(Vec<u8>, Vec<String>, bool), SoundCopyError> {
    let io = |e: std::io::Error| SoundCopyError::Io(e.to_string());
    let exists = plan.csv_path.is_file();
    let header = if exists { try_header(&plan.csv_path).unwrap_or_default() } else { NEW_HEADER.iter().map(|s| (*s).to_owned()).collect() };
    let mut newline = "\r\n";
    let mut existing: Vec<u8> = Vec::new();
    if exists {
        existing = fs::read(&plan.csv_path).map_err(io)?;
        newline = detect_newline(&existing);
    }
    let rows: Vec<String> = plan.variants.iter().map(|v| row(plan, *v, &header)).collect();
    let mut text = String::new();
    if !exists {
        text.push_str(&NEW_HEADER.join(","));
        text.push_str(newline);
    } else if existing.last().is_some_and(|b| *b != b'\n') {
        text.push_str(newline);
    }
    for r in &rows {
        text.push_str(r);
        text.push_str(newline);
    }
    let appended = text.into_bytes();
    if let Some(dir) = plan.csv_path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let mut options = fs::OpenOptions::new();
    if exists { options.append(true) } else { options.write(true).create_new(true) };
    let mut file = options.open(&plan.csv_path).map_err(io)?;
    file.write_all(&appended).map_err(io)?;
    Ok((appended, rows, !exists))
}

fn row(plan: &StockSoundCopyPlan, variant: i32, header: &[String]) -> String {
    let mut cells = vec![String::new(); header.len()];
    let mut set = |column: &str, value: String| {
        if let Some(i) = index_of(header, column) {
            cells[i] = value;
        }
    };
    set("Name", plan.alias.clone());
    set("Storage", storage_column(&plan.storage).to_owned());
    set("FileSpec", plan.file_spec(variant));
    set("Looping", if plan.looping { "looping" } else { "nonlooping" }.to_owned());
    set("Bus", DEFAULT_BUS.to_owned());
    cells.iter().map(|c| quote(c)).collect::<Vec<_>>().join(",")
}

fn quote(cell: &str) -> String {
    if cell.contains([',', '"', '\r', '\n']) { format!("\"{}\"", cell.replace('"', "\"\"")) } else { cell.to_owned() }
}

// ── Undo ─────────────────────────────────────────────────────────────────

/// Takes back a copy: the audio files it wrote, the folders it made (when they are empty), its rows (or the CSV, when
/// the copy created it and nothing else is in it). Rows the user has edited since stay, and are named.
pub fn undo(result: &StockSoundCopyResult) -> StockSoundUndoResult {
    let mut kept = Vec::new();
    let (files_removed, dirs_removed) = remove(&result.files, &result.dirs_created);
    let mut rows_removed = false;
    let mut csv_deleted = false;
    if let Ok(bytes) = fs::read(&result.csv_path) {
        let at = if result.appended.is_empty() { None } else { last_index_of(&bytes, &result.appended) };
        match at {
            None => kept.push(format!("{} has changed since the copy, so its rows stay.", file_name_of(&result.csv_path))),
            Some(at) => {
                let mut rest = bytes[..at].to_vec();
                rest.extend_from_slice(&bytes[at + result.appended.len()..]);
                if result.csv_created && rest.iter().all(|b| matches!(b, b'\r' | b'\n' | b' ')) {
                    if fs::remove_file(&result.csv_path).is_ok() {
                        csv_deleted = true;
                    }
                } else {
                    let _ = fs::write(&result.csv_path, rest);
                }
                rows_removed = true;
            }
        }
    }
    for file in result.files.iter().filter(|f| f.exists()) {
        kept.push(format!("{} could not be removed.", file_name_of(file)));
    }
    StockSoundUndoResult { files_removed, dirs_removed, rows_removed, csv_deleted, kept }
}

/// Deletes the files, then the folders that are empty (deepest first); how many of each went. Failures are skipped:
/// a file a player still holds stays, and is reported by the caller.
fn remove(files: &[PathBuf], dirs: &[PathBuf]) -> (usize, usize) {
    let mut removed_files = 0;
    for file in files {
        if file.is_file() && fs::remove_file(file).is_ok() {
            removed_files += 1;
        }
    }
    let mut ordered: Vec<&PathBuf> = dirs.iter().collect();
    ordered.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
    let mut removed_dirs = 0;
    for dir in ordered {
        let empty = fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none());
        if dir.is_dir() && empty && fs::remove_dir(dir).is_ok() {
            removed_dirs += 1;
        }
    }
    (removed_files, removed_dirs)
}

/// The folders from `folder` upward that don't exist yet, deepest first.
fn missing_dirs(folder: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    let mut dir = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    while !dir.as_os_str().is_empty() && !dir.is_dir() {
        missing.push(dir.clone());
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
    missing
}

fn last_index_of(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).rev().find(|&i| &haystack[i..i + needle.len()] == needle)
}

// ── Reading a soundalias CSV ─────────────────────────────────────────────

fn detect_newline(bytes: &[u8]) -> &'static str {
    match bytes.iter().position(|b| *b == b'\n') {
        Some(lf) if lf > 0 && bytes[lf - 1] == b'\r' => "\r\n",
        Some(_) => "\n",
        None => "\r\n",
    }
}

fn index_of(header: &[String], column: &str) -> Option<usize> {
    header.iter().position(|h| h.trim().eq_ignore_ascii_case(column))
}

fn try_header(path: &Path) -> Option<Vec<String>> {
    let bytes = fs::read(path).ok()?;
    Some(read_csv(&text_of(&bytes)).0)
}
