//! The store over a real BO3 install's GDTs (read only). Skipped unless `APEX_TEST_BO3` names the install root; it
//! only ever opens `<root>/source_data/**/*.gdt` (and `.gdtx`) for reading and writes nothing anywhere: the save at the
//! end is spliced in memory.

#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]
#![allow(clippy::print_stderr, reason = "the corpus timings are the point of this test")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]
#![allow(clippy::too_many_lines, reason = "one corpus pass, timed step by step")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::splice::splice;
use ap_gdt::stamp::Stamp;
use ap_model::record::Timestamp;
use ap_model::store::{AssetStore, GdtLoad, MemorySource, SidecarLoad, UNKNOWN_TYPE};

fn files_under(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            files_under(&p, ext, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

#[test]
fn ap_brw_05_the_whole_corpus_loads_lazily_and_takes_an_edit() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else {
        eprintln!("skipped: APEX_TEST_BO3 is not set");
        return;
    };
    let root = PathBuf::from(root);
    let enc = GdtEncoding::western();
    let mut paths = Vec::new();
    files_under(&root.join("source_data"), "gdt", &mut paths);
    paths.sort();

    // The app's side: read and index every file (ap-files does this in parallel; here one thread, timed apart).
    let t_read = Instant::now();
    let mut source = MemorySource::new();
    let mut bytes_total = 0usize;
    let mut raw: Vec<(PathBuf, Arc<[u8]>)> = Vec::with_capacity(paths.len());
    for p in &paths {
        let bytes: Arc<[u8]> = std::fs::read(p).unwrap().into();
        bytes_total += bytes.len();
        source.insert(p.clone(), bytes.clone());
        raw.push((p.clone(), bytes));
        let side = ap_model::sidecar::path_for(p);
        if let Ok(b) = std::fs::read(&side) {
            source.insert(side, b);
        }
    }
    let read = t_read.elapsed();
    let t_index = Instant::now();
    let loads: Vec<GdtLoad> = raw
        .iter()
        .map(|(p, bytes)| {
            let name = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            let side = ap_model::sidecar::path_for(p);
            let sidecar = source.read_all(&side).map(|b| SidecarLoad {
                path: side.clone(),
                stamp: Some(Stamp::of(&b)),
                assets: index(&b, enc),
                recovered: false,
            });
            GdtLoad { name, path: Some(p.clone()), stamp: Some(Stamp::of(bytes)), assets: index(bytes, enc), sidecar }
        })
        .collect();
    let indexed = t_index.elapsed();

    // The model's side.
    let t_store = Instant::now();
    let mut store = AssetStore::new(Arc::new(source.clone()), enc);
    store.add_gdts(loads);
    let built = t_store.elapsed();
    let assets = store.len();
    let unknown = store.records().filter(|(_, r)| r.type_name() == UNKNOWN_TYPE).count();
    let derived = store.records().filter(|(_, r)| r.is_derived()).count();
    assert!(assets > 50_000, "expected the full corpus, got {assets}");
    assert!(store.records().all(|(_, r)| !r.is_materialized()), "loading reads no values");

    let t_resolve = Instant::now();
    store.resolve_types();
    let resolved = t_resolve.elapsed();

    let t_plan_empty = Instant::now();
    assert!(store.plan_save(Some(&root), &[]).is_empty());
    let planned_empty = t_plan_empty.elapsed();

    let t_mat = Instant::now();
    let ids: Vec<_> = store.records().map(|(id, _)| id).collect();
    let mut props = 0usize;
    for &id in &ids {
        props += store.values(id).len();
    }
    let materialized = t_mat.elapsed();

    // An edit in memory, planned and spliced into the bytes as read: it must verify and change one asset.
    let target = ids
        .iter()
        .copied()
        .find(|&id| {
            store.record(id).type_name().ends_with("weapon")
                && !store.record(id).is_derived()
                && store.values(id).len() > 20
        })
        .expect("a root weapon");
    let key = store.values(target).keys().next().unwrap().to_owned();
    store.set_value(target, &key, Some("apex_corpus_edit"), false, Timestamp(0));
    let t_plan = Instant::now();
    let plan = store.plan_save(Some(&root), &[]);
    let planned = t_plan.elapsed();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert_eq!(plan.files.len(), 1);
    let file = &plan.files[0];
    let original = source.read_all(&file.path).unwrap();
    let result = splice(&original, &file.edits, false, enc).expect("splice verifies");
    assert!(result.conflicts.is_empty() && result.problems.is_empty());
    let new = result.bytes.unwrap();
    assert!(result.changed);
    let grown = new.len() as isize - original.len() as isize;
    let old_value_len = store.baseline_value(target, &key).map_or(0, str::len) as isize;
    assert_eq!(grown, "apex_corpus_edit".len() as isize - old_value_len, "only the value's bytes changed");

    eprintln!(
        "corpus: {} GDTs ({} MiB), {} assets ({} derived, {} unknown type), {} values\n  read {:?}, index {:?} (app side)\n  build store {:?}, resolve types again {:?}, empty plan {:?}\n  materialize every asset {:?}, one-edit plan {:?}",
        paths.len(),
        bytes_total >> 20,
        assets,
        derived,
        unknown,
        props,
        read,
        indexed,
        built,
        resolved,
        planned_empty,
        materialized,
        planned
    );
    assert!(built.as_secs_f64() < 1.0, "building the store took {built:?}");
}

trait ReadAll {
    fn read_all(&self, path: &Path) -> Option<Vec<u8>>;
}

impl ReadAll for MemorySource {
    fn read_all(&self, path: &Path) -> Option<Vec<u8>> {
        use ap_model::store::BodySource;
        self.read(path, 0..usize::MAX).map(|c| c.into_owned())
    }
}
