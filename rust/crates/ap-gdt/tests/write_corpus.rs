//! The splice over every GDT of a real BO3 install (C#'s `--save-corpus` / RealFileChecks), when `APEX_TEST_BO3`
//! names one; otherwise it returns at once. The install is only read: every file is spliced in memory and nothing is
//! written, created or deleted under it. For each `*.gdt` under `<root>/source_data`: (a) a no-op splice gives the
//! same bytes; (b) one value in one asset (an asset near the middle, a key it has once) set to a new value passes the
//! splice's own check and changes only that value's bytes.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::print_stderr,
    reason = "a test reads the install named by the environment and reports what it covered"
)]

use std::path::{Path, PathBuf};

use ap_gdt::edits::{AssetEdit, DiskRef, ValueMap, eq_ignore_case};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::{self, Layout};
use ap_gdt::splice;

fn gdts(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            gdts(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdt")) {
            out.push(path);
        }
    }
}

/// An asset near the middle of the file with a key it has once, as C#'s `PickEditable`.
fn one_edit(file: &[u8], layout: &Layout, enc: GdtEncoding) -> Option<(AssetEdit, usize, usize, String)> {
    let n = layout.assets.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| i.abs_diff(n / 2));
    for i in order {
        let a = &layout.assets[i];
        let (props, regular) = layout::scan_props(file, a, enc);
        if !regular || !a.closed || props.is_empty() {
            continue;
        }
        let half = props.len() / 2;
        for p in props[half..].iter().chain(&props[..half]) {
            if props.iter().filter(|q| eq_ignore_case(&q.key, &p.key)).count() != 1 || p.value.contains('\u{FFFD}') {
                continue;
            }
            let value = if p.value.ends_with(|c: char| c.is_ascii_digit()) {
                format!("{}7", p.value)
            } else {
                format!("{}_apex", p.value)
            };
            let mut set = ValueMap::new();
            set.insert(p.key.clone(), Some(value.clone()));
            let edit = AssetEdit {
                disk: Some(DiskRef {
                    name: a.name.clone(),
                    parent: a.is_derived.then(|| a.type_or_parent.clone()),
                    body_offset: a.body_start,
                    gdf_type: (!a.is_derived).then(|| a.type_or_parent.clone()),
                }),
                name: a.name.clone(),
                gdf_type: if a.is_derived { String::new() } else { a.type_or_parent.clone() },
                parent: a.is_derived.then(|| a.type_or_parent.clone()),
                set: Some(set),
                baseline: Some(layout::read_values(a.body(file), enc)),
                ..AssetEdit::default()
            };
            return Some((edit, p.value_start, p.value_end, value));
        }
    }
    None
}

#[test]
fn ap_data_17_21_every_install_gdt_round_trips_and_takes_one_edit() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else {
        eprintln!("skipped: APEX_TEST_BO3 is not set");
        return;
    };
    let mut files = Vec::new();
    gdts(&Path::new(&root).join("source_data"), &mut files);
    files.sort();
    assert!(!files.is_empty(), "no GDTs under {root}\\source_data");

    let enc = GdtEncoding::western();
    let (mut noop_bad, mut edit_bad) = (Vec::new(), Vec::new());
    let (mut edited, mut no_editable, mut bytes, mut assets) = (0usize, 0usize, 0usize, 0usize);
    for path in &files {
        let Ok(original) = std::fs::read(path) else { continue };
        let rel = path.strip_prefix(&root).unwrap_or(path).display().to_string();
        bytes += original.len();
        let layout = Layout::scan(&original, enc);
        assets += layout.assets.len();

        match splice::splice(&original, &[], false, enc) {
            Ok(r) if r.bytes.as_deref() == Some(original.as_slice()) && !r.changed => {}
            Ok(r) => noop_bad.push(format!("{rel}: {:?} {:?}", r.problems, r.conflicts)),
            Err(e) => noop_bad.push(format!("{rel}: {e}")),
        }

        let Some((edit, start, end, value)) = one_edit(&original, &layout, enc) else {
            no_editable += 1;
            continue;
        };
        edited += 1;
        let mut want = original[..start].to_vec();
        want.extend_from_slice(&enc.encode(&value).unwrap());
        want.extend_from_slice(&original[end..]);
        match splice::splice(&original, &[edit], false, enc) {
            Ok(r) if r.bytes.as_deref() == Some(want.as_slice()) && r.placed.len() == 1 => {}
            Ok(r) => edit_bad.push(format!("{rel}: {:?} {:?}", r.problems, r.conflicts)),
            Err(e) => edit_bad.push(format!("{rel}: {e}")),
        }
    }
    eprintln!(
        "corpus: {} GDTs ({:.0} MB, {assets} assets); no-op identical in {}/{}; one edit changes only its bytes in {}/{edited} ({no_editable} have no editable value)",
        files.len(),
        bytes as f64 / 1_048_576.0,
        files.len() - noop_bad.len(),
        files.len(),
        edited - edit_bad.len(),
    );
    assert!(noop_bad.is_empty(), "no-op: {:#?}", &noop_bad[..noop_bad.len().min(10)]);
    assert!(edit_bad.is_empty(), "one edit: {:#?}", &edit_bad[..edit_bad.len().min(10)]);
}
