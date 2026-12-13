//! What a save says (C# `MainViewModel.Save.cs` `ApplySaveResult`, `SavedText`, `WithResolution`, `OpenConflicts`;
//! AP-SAVE-02, AP-SAVE-15, AP-SAVE-21): the status line, the banner, and the conflict dialog's items. Pure: it reads a
//! save's results and the plan they came from.

use ap_files::{FileResult, SaveResult, SaveStatus};
use ap_gdt::edits::{AssetConflict, AssetConflictKind};
use ap_model::plan::{EditTag, FileTarget, SavePlan};
use ap_model::query::group_thousands;
use ap_model::record::GdtId;

pub const NOT_SAVED: &str = "Not saved. Your changes are still here.";
pub const NOTHING_TO_SAVE: &str = "Nothing to save: the GDTs already hold every change.";
pub const SAMPLE_DATA: &str = "This is sample data (no BO3 install was found), so there are no GDT files to save to.";
pub const COULD_NOT_SAVE: &str = "Apex couldn't save. Your changes are still here; nothing was written.";

fn plural(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", group_thousands(n), if n == 1 { "" } else { "s" })
}

fn file_name(f: &FileResult) -> String {
    f.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// The save's line: "Saved N assets in M GDTs"; with a `.gdtx` written, the files are named (up to two) or counted.
pub fn saved_text(assets: usize, gdts: usize, saved: &[(String, bool)]) -> String {
    let sidecars = saved.iter().filter(|(_, x)| *x).count();
    if sidecars == 0 {
        return format!("Saved {} in {}", plural(assets, "asset"), plural(gdts, "GDT"));
    }
    if saved.len() <= 2 {
        let mut files: Vec<&(String, bool)> = saved.iter().collect();
        files.sort_by_key(|(_, x)| *x);
        return format!("Saved {}", files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" and "));
    }
    let plain = saved.len() - sidecars;
    let gdts = if plain > 0 { format!("{} and ", plural(plain, "GDT")) } else { String::new() };
    format!("Saved {}: {gdts}{}", plural(assets, "asset"), plural(sidecars, ".gdtx file"))
}

/// The line after the conflict dialog's choices ("Took the file's version of x. Saved 2 assets in 1 GDT"), so a
/// save that follows the user's choices never reads as if they hadn't been made. `None` line: nothing was written.
pub fn with_resolution(taken: Option<String>, line: Option<String>) -> String {
    match (taken, line) {
        (None, line) => line.unwrap_or_else(|| NOTHING_TO_SAVE.to_owned()),
        (Some(t), None) => format!("{t}. Nothing else to save."),
        (Some(t), Some(l)) => format!("{t}. {l}"),
    }
}

/// "a and b", or "a, b and N more".
pub fn names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", group_thousands(rest.len())),
    }
}

/// A banner after a save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveAlert {
    pub text: String,
    pub detail: String,
    pub retry: bool,
}

/// How a save's results read: the line, a banner, and which files' conflicts the dialog lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveReport {
    /// Before the resolution prefix: `None` means nothing was written ("Nothing to save…" or the resolution alone).
    pub line: Option<String>,
    /// The line is "Not saved…" whatever the resolution says.
    pub not_saved: bool,
    pub alert: Option<SaveAlert>,
    /// Indices of the files the conflict dialog lists.
    pub conflicts: Vec<usize>,
}

fn gdt_of(target: FileTarget) -> GdtId {
    match target {
        FileTarget::Gdt(g) | FileTarget::Sidecar(g) => g,
    }
}

fn is_failure(s: SaveStatus) -> bool {
    matches!(s, SaveStatus::Locked | SaveStatus::ReadOnly | SaveStatus::Invalid | SaveStatus::Failed)
}

/// The line when nothing was written: the files named, so the GDTs still holding unsaved changes are plain.
pub fn not_saved_line(files: &[String]) -> String {
    if files.is_empty() { NOT_SAVED.to_owned() } else { format!("Not saved: {}. Your changes are still here.", names(files)) }
}

/// A file's message with the file named, unless it already names it ("b.gdt is in use by another program.").
pub fn naming_file(message: &str, file: &str) -> String {
    if file.is_empty() || message.to_lowercase().contains(&file.to_lowercase()) {
        message.to_owned()
    } else if message.is_empty() {
        format!("Apex couldn't save {file}.")
    } else {
        format!("{file}: {message}")
    }
}

/// Reads a save's results (in plan order). `assets_saved` is the commit's count of assets in written files.
pub fn report(plan: &SavePlan, result: &SaveResult, assets_saved: usize) -> SaveReport {
    let files = &result.files;
    // A GDT and its .gdtx are one GDT to the user, saved once every file of it this save wrote is in.
    let mut groups: Vec<GdtId> = plan.files.iter().map(|f| gdt_of(f.target)).collect();
    groups.sort_unstable();
    groups.dedup();
    let saved_gdts = groups
        .iter()
        .filter(|g| {
            let mine: Vec<&FileResult> =
                plan.files.iter().zip(files).filter(|(p, _)| gdt_of(p.target) == **g).map(|(_, f)| f).collect();
            mine.iter().any(|f| f.status == SaveStatus::Saved) && mine.iter().all(|f| f.succeeded())
        })
        .count();
    let saved_files: Vec<(String, bool)> = plan
        .files
        .iter()
        .zip(files)
        .filter(|(_, f)| f.status == SaveStatus::Saved)
        .map(|(p, f)| (file_name(f), p.is_sidecar()))
        .collect();
    let mut conflicts: Vec<usize> = (0..files.len()).filter(|&i| files[i].status == SaveStatus::Conflict).collect();
    // A new GDT whose file already exists has nothing to choose between: the banner says so.
    let nothing_to_choose = |i: &usize| !files[*i].changed_on_disk && files[*i].conflicts.is_empty();
    let mut failed = (0..files.len()).find(|&i| is_failure(files[i].status));
    if failed.is_none() {
        failed = conflicts.iter().copied().find(nothing_to_choose);
    }
    conflicts.retain(|i| !nothing_to_choose(i));
    let saved_line = (saved_gdts > 0).then(|| saved_text(assets_saved, saved_gdts, &saved_files));

    if !conflicts.is_empty() {
        let names: Vec<String> = conflicts.iter().map(|&i| file_name(&files[i])).collect();
        let tail = format!("Not saved: {} changed on disk", names.join(", "));
        let line = Some(saved_line.map_or_else(|| tail.clone(), |s| format!("{s}. {tail}")));
        return SaveReport { line, not_saved: false, alert: None, conflicts };
    }
    let Some(failed) = failed else {
        return SaveReport { line: saved_line, not_saved: false, alert: None, conflicts };
    };
    let f = &files[failed];
    // Every file left unwritten, not only the first failure: one held back by another's failure still has changes.
    let unsaved: Vec<String> = (0..files.len())
        .filter(|&i| i == failed || is_failure(files[i].status) || files[i].status == SaveStatus::NotWritten)
        .map(|i| file_name(&files[i]))
        .collect();
    let (line, not_saved) = match saved_line {
        None => (Some(not_saved_line(&unsaved)), true),
        Some(s) => (Some(format!("{s}. Not saved: {}", names(&unsaved))), false),
    };
    let retry = matches!(f.status, SaveStatus::Locked | SaveStatus::ReadOnly | SaveStatus::Failed);
    // Named by file: a .gdtx saved without its GDT is the one case where "GDTs" would say less than happened.
    let message = naming_file(&f.message, &file_name(f));
    let text = match saved_files.len() {
        0 => message,
        1 => format!("Saved {}, but not all: {message}", saved_files[0].0),
        n => format!("Saved {} files, but not all: {message}", group_thousands(n)),
    };
    // The other files left unwritten say why in the tooltip, after the first failure's own detail.
    let others = (0..files.len())
        .filter(|&i| i != failed && (is_failure(files[i].status) || files[i].status == SaveStatus::NotWritten))
        .map(|i| naming_file(&files[i].message, &file_name(&files[i])));
    let detail = f
        .detail
        .iter()
        .chain(&f.problems)
        .filter(|s| !s.is_empty())
        .cloned()
        .chain(others)
        .collect::<Vec<_>>()
        .join("\n");
    SaveReport { line, not_saved, alert: Some(SaveAlert { text, detail, retry }), conflicts }
}

/// One asset in the conflict dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictItem {
    pub file: String,
    pub asset: String,
    pub what: String,
    /// Per key: "damage · yours 45 · file 50 (was 40)".
    pub lines: Vec<String>,
    pub can_choose: bool,
    pub keep_mine: bool,
    pub kind: AssetConflictKind,
    /// What the edit was for, in the plan: how the choice reaches the session.
    pub tag: Option<EditTag>,
}

fn show(v: Option<&str>) -> String {
    match v {
        None => "(unset)".to_owned(),
        Some("") => "(empty)".to_owned(),
        Some(v) => v.to_owned(),
    }
}

/// The dialog's item for one conflict. `edit_name` is the name the session writes; `materialized`: the session holds
/// the asset's values (so it can be written back when the file lost it).
pub fn conflict_item(
    file: &str,
    c: &AssetConflict,
    edit_name: &str,
    tag: Option<EditTag>,
    materialized: bool,
) -> ConflictItem {
    let (what, can_choose) = match c.kind {
        AssetConflictKind::ValuesChanged => ("Changed on disk too".to_owned(), true),
        AssetConflictKind::MissingOnDisk => ("No longer in the file".to_owned(), materialized),
        AssetConflictKind::ChangedBeforeDelete => ("You deleted it; it was changed on disk".to_owned(), true),
        AssetConflictKind::NameTaken => {
            (format!("The file already has an asset named {edit_name}. Rename yours, then save."), false)
        }
        AssetConflictKind::Ambiguous => {
            ("The file now has several assets with this name. Fix the file, then save.".to_owned(), false)
        }
    };
    let lines = c
        .keys
        .iter()
        .map(|k| {
            if c.kind == AssetConflictKind::ChangedBeforeDelete {
                format!("{} · file {} (was {})", k.key, show(k.on_disk.as_deref()), show(k.was.as_deref()))
            } else {
                format!(
                    "{} · yours {} · file {} (was {})",
                    k.key,
                    show(k.mine.as_deref()),
                    show(k.on_disk.as_deref()),
                    show(k.was.as_deref())
                )
            }
        })
        .collect();
    ConflictItem { file: file.to_owned(), asset: c.asset.clone(), what, lines, can_choose, keep_mine: true, kind: c.kind, tag }
}

/// The dialog's summary line.
pub fn conflict_summary(files: &[&FileResult], items: usize) -> String {
    let names = files.iter().map(|f| file_name(f)).collect::<Vec<_>>().join(", ");
    let them = if files.len() == 1 { "it" } else { "them" };
    if items > 0 {
        return format!("{names} changed on disk since Apex read {them}. For each asset below, keep your version or take the file's.");
    }
    if files.iter().all(|f| f.changed_on_disk) {
        format!("{names} changed on disk since Apex read {them}. None of your changes overlap, so saving keeps both.")
    } else {
        files.first().map(|f| f.message.clone()).unwrap_or_default()
    }
}

/// Whether Save can go ahead: every item choosable, and every file either changed on disk or with items.
pub fn can_resolve(files: &[&FileResult], items: &[ConflictItem]) -> bool {
    items.iter().all(|i| i.can_choose) && files.iter().all(|f| f.changed_on_disk || !f.conflicts.is_empty())
}

/// What the save after the dialog says first: "Took the file's version of a; Kept b as the file has it (not deleted)".
pub fn resolution(took: &[String], undeleted: &[String]) -> Option<String> {
    let mut said = Vec::new();
    if !took.is_empty() {
        said.push(format!("Took the file's version of {}", names(took)));
    }
    if !undeleted.is_empty() {
        let it = if undeleted.len() == 1 { "it" } else { "them" };
        said.push(format!("Kept {} as the file has {it} (not deleted)", names(undeleted)));
    }
    (!said.is_empty()).then(|| said.join("; "))
}

#[cfg(test)]
#[path = "save_text_tests.rs"]
mod tests;
