//! The soundalias CSVs a stock sound's alias can be added to (C# `StockSoundCopyViewModel.CsvChoices`, AP-SND-25):
//! "New file: stock_sounds.csv" when it doesn't exist, the last CSV used, then up to 400 CSVs under the aliases folder,
//! newest first.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::sound_copier::NEW_FILE_NAME;

/// The most CSVs listed from the aliases folder.
pub const MAX_CSVS: usize = 400;

/// One choice in the dialog's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundCsvChoice {
    /// What the list says: "New file: stock_sounds.csv", a path relative to the aliases folder, or the full path when
    /// the file is outside it.
    pub label: String,
    pub path: PathBuf,
    /// Faint text after the label ("aliases" for the new file).
    pub detail: String,
}

impl SoundCsvChoice {
    fn new_file(path: PathBuf) -> Self {
        Self { label: format!("New file: {NEW_FILE_NAME}"), path, detail: "aliases".to_owned() }
    }

    /// A CSV picked by hand (Browse…): its full path.
    pub fn picked(path: PathBuf) -> Self {
        Self { label: path.to_string_lossy().into_owned(), path, detail: String::new() }
    }

    fn existing(aliases_dir: &Path, path: &Path) -> Self {
        let label = match path.strip_prefix(aliases_dir) {
            Ok(relative) => relative.to_string_lossy().into_owned(),
            Err(_) => path.to_string_lossy().into_owned(),
        };
        Self { label, path: path.to_path_buf(), detail: String::new() }
    }
}

/// The CSVs a copy can go into, in the order the dialog lists them. Never empty.
pub fn csv_choices(aliases_dir: &Path, last_csv: Option<&Path>) -> Vec<SoundCsvChoice> {
    let mut list: Vec<SoundCsvChoice> = Vec::new();
    let new_path = aliases_dir.join(NEW_FILE_NAME);
    let mut seen: Vec<String> = Vec::new();
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    if !new_path.is_file() {
        seen.push(key(&new_path));
        list.push(SoundCsvChoice::new_file(new_path.clone()));
    }
    if let Some(last) = last_csv.filter(|p| p.is_file())
        && !seen.contains(&key(last))
    {
        seen.push(key(last));
        list.push(SoundCsvChoice::existing(aliases_dir, last));
    }
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    collect(aliases_dir, &mut found);
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path) in found.into_iter().take(MAX_CSVS) {
        if !seen.contains(&key(&path)) {
            seen.push(key(&path));
            list.push(SoundCsvChoice::existing(aliases_dir, &path));
        }
    }
    if list.is_empty() {
        list.push(SoundCsvChoice::new_file(new_path));
    }
    list
}

/// Every `.csv` under `dir`, with its last write time.
fn collect(dir: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv")) {
            let modified = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((modified, path));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use super::*;

    fn touch(path: &Path, age_seconds: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age_seconds)).unwrap();
    }

    #[test]
    fn ap_snd_25_new_file_first_then_the_last_used_then_the_rest_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let aliases = dir.path();
        touch(&aliases.join("old.csv"), 3000);
        touch(&aliases.join("sub").join("newer.csv"), 100);
        touch(&aliases.join("mid.csv"), 1000);
        let choices = csv_choices(aliases, Some(&aliases.join("mid.csv")));
        let labels: Vec<_> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["New file: stock_sounds.csv", "mid.csv", "sub\\newer.csv", "old.csv"]);
        assert_eq!(choices[0].detail, "aliases");
    }

    #[test]
    fn ap_snd_25_the_new_file_is_not_offered_when_it_exists_and_the_list_is_never_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(csv_choices(dir.path(), None).len(), 1);
        touch(&dir.path().join("stock_sounds.csv"), 10);
        let choices = csv_choices(dir.path(), None);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].label, "stock_sounds.csv");
        assert_eq!(csv_choices(&dir.path().join("missing"), None)[0].label, "New file: stock_sounds.csv");
    }

    #[test]
    fn ap_snd_25_a_last_used_csv_outside_the_folder_shows_its_full_path() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        touch(&outside.path().join("mine.csv"), 5);
        let choices = csv_choices(dir.path(), Some(&outside.path().join("mine.csv")));
        assert_eq!(choices[1].label, outside.path().join("mine.csv").to_string_lossy());
    }
}
