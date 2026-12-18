//! What the clone dialog says once the helper has answered (AP-LIB-11): the copy's result, and what Undo did. Plain
//! functions of the helper's answers, so the words are tested without a window or a helper.

use ap_stock::{StockExtractResult, StockUndoResult};

use super::{kind_word, plural};

/// The result screen after a copy.
#[derive(Debug, PartialEq, Eq)]
pub struct Summary {
    pub title: String,
    pub detail: String,
    /// The lines to add to a zone file.
    pub zone_lines: String,
    pub notes: Vec<String>,
    /// The helper kept a manifest, so the copy can be taken back.
    pub can_undo: bool,
}

/// How many assets the copy made and what it wrote, with what was renamed, left out or not found.
pub fn summarise(result: &StockExtractResult) -> Summary {
    let assets = result.entries;
    let mut by_kind: Vec<(String, usize)> = Vec::new();
    for f in &result.files {
        match by_kind.iter_mut().find(|(k, _)| *k == f.kind) {
            Some((_, n)) => *n += 1,
            None => by_kind.push((f.kind.clone(), 1)),
        }
    }
    by_kind.sort_by_key(|k| std::cmp::Reverse(k.1));
    let gdt_name = result.gdt.rsplit(['/', '\\']).next().unwrap_or_default();
    let wrote: Vec<String> = by_kind.iter().map(|(k, n)| format!("{n} {}", kind_word(k, *n))).collect();
    let detail = format!(
        "{}{}",
        if gdt_name.is_empty() { String::new() } else { format!("Entries are in {gdt_name}. ") },
        if wrote.is_empty() { String::new() } else { format!("Wrote {}.", wrote.join(", ")) }
    );
    let mut notes = Vec::new();
    if !result.renames.is_empty() {
        notes.push(format!(
            "{} renamed, for example {} → {}.",
            result.renames.len(),
            result.renames[0].from,
            result.renames[0].to
        ));
    }
    for s in result.skipped.iter().take(4) {
        notes.push(format!("Not copied: {} {} ({}).", s.type_, s.name, s.why));
    }
    if result.skipped.len() > 4 {
        notes.push(format!("…and {} more not copied.", result.skipped.len() - 4));
    }
    for s in result.unresolved.iter().take(3) {
        notes.push(format!("Not found: {} {} ({}).", s.type_, s.name, s.why));
    }
    notes.extend(result.notes.iter().take(3).cloned());
    Summary {
        title: format!("Created {} local asset{}", ap_model::query::group_thousands(assets), plural(assets)),
        detail,
        zone_lines: result.zone.join("\n"),
        notes,
        can_undo: result.manifest.as_deref().is_some_and(|m| !m.is_empty()),
    }
}

/// The status bar's line after a copy.
pub fn created_status(result: &StockExtractResult, target_name: &str) -> String {
    let n = result.entries;
    format!("Created {} local asset{} from {} in {target_name}", ap_model::query::group_thousands(n), plural(n), result.name)
}

/// The title and detail after Undo.
pub fn undone(u: &StockUndoResult) -> (String, String) {
    let title = format!(
        "Undone: {} file{} removed{}",
        u.deleted,
        plural(u.deleted),
        if u.restored > 0 { format!(", {} restored", u.restored) } else { String::new() }
    );
    let detail = if u.kept_changed.is_empty() {
        "Everything the copy wrote is gone.".to_owned()
    } else {
        format!(
            "{} file{} changed since and kept: {}.",
            u.kept_changed.len(),
            if u.kept_changed.len() == 1 { " was" } else { "s were" },
            u.kept_changed.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        )
    };
    (title, detail)
}

#[cfg(test)]
mod tests {
    use ap_stock::{StockError, StockFile, StockRename, StockSkipped};

    use super::*;
    use crate::stock::clone::plan;

    fn file(kind: &str) -> StockFile {
        StockFile { path: format!("x.{kind}"), kind: kind.to_owned(), bytes: 1 }
    }

    fn skipped(name: &str) -> StockSkipped {
        StockSkipped { type_: "image".into(), name: name.into(), why: "no source".into() }
    }

    #[test]
    fn ap_lib_11_a_finished_copy_counts_what_it_made_and_wrote_and_offers_undo() {
        let result = StockExtractResult {
            name: "ar_standard".into(),
            gdt: r"C:\bo3\source_data\zm_guns.gdt".into(),
            entries: 4,
            files: vec![file("export"), file("image"), file("image"), file("image"), file("gdt")],
            renames: vec![StockRename { type_: "xmodel".into(), from: "ar_standard".into(), to: "zm_guns_ar_standard".into() }],
            zone: vec!["xmodel,a".into(), "image,b".into()],
            skipped: (0..6).map(|i| skipped(&format!("s{i}"))).collect(),
            unresolved: vec![StockSkipped { type_: "material".into(), name: "m".into(), why: "gone".into() }],
            notes: vec!["one".into(), "two".into(), "three".into(), "four".into()],
            manifest: Some("m.json".into()),
            ..Default::default()
        };
        let s = summarise(&result);
        assert_eq!(s.title, "Created 4 local assets");
        assert_eq!(s.detail, "Entries are in zm_guns.gdt. Wrote 3 textures, 1 model export, 1 GDT file.");
        assert_eq!(s.zone_lines, "xmodel,a\nimage,b");
        assert!(s.can_undo);
        assert_eq!(s.notes[0], "1 renamed, for example ar_standard → zm_guns_ar_standard.");
        assert_eq!(s.notes[1], "Not copied: image s0 (no source).");
        assert_eq!(s.notes[5], "…and 2 more not copied.");
        assert_eq!(s.notes[6], "Not found: material m (gone).");
        assert_eq!(&s.notes[7..], ["one", "two", "three"], "three notes of the helper's at most");
        assert_eq!(created_status(&result, "zm_castle"), "Created 4 local assets from ar_standard in zm_castle");
    }

    #[test]
    fn ap_lib_11_one_asset_is_singular_and_no_manifest_means_no_undo() {
        let result = StockExtractResult { entries: 1, manifest: Some(String::new()), ..Default::default() };
        let s = summarise(&result);
        assert_eq!(s.title, "Created 1 local asset");
        assert_eq!(s.detail, "");
        assert!(!s.can_undo, "an empty manifest has nothing to take back");
        assert!(!summarise(&StockExtractResult::default()).can_undo);
    }

    #[test]
    fn ap_lib_11_undo_says_what_went_and_what_was_kept() {
        let clean = StockUndoResult { deleted: 1, restored: 0, kept_changed: vec![], missing: vec![] };
        assert_eq!(undone(&clean), ("Undone: 1 file removed".to_owned(), "Everything the copy wrote is gone.".to_owned()));
        let kept = StockUndoResult { deleted: 5, restored: 2, kept_changed: vec!["a.gdt".into()], missing: vec![] };
        assert_eq!(
            undone(&kept),
            ("Undone: 5 files removed, 2 restored".to_owned(), "1 file was changed since and kept: a.gdt.".to_owned())
        );
        let many = StockUndoResult { deleted: 0, restored: 0, kept_changed: (0..5).map(|i| format!("f{i}")).collect(), missing: vec![] };
        assert_eq!(undone(&many).1, "5 files were changed since and kept: f0, f1, f2.");
    }

    #[test]
    fn ap_lib_11_a_copy_that_failed_part_way_offers_undo_only_when_the_helper_named_a_manifest() {
        let part = StockError::Helper { message: "disk full".into(), manifest: Some("m.json".into()) };
        assert_eq!(part.manifest(), Some("m.json"));
        assert_eq!(
            plan::failure("disk full", part.manifest().is_some()),
            "disk full Part of the copy was written; Undo takes it back."
        );
        assert_eq!(plan::failure("disk full", false), "disk full");
    }
}
