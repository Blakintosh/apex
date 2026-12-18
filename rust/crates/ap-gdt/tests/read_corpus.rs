//! Reads a real BO3 install's GDTs (read only) and checks the indexer and parser against them. Skipped unless
//! `APEX_TEST_BO3` names the install root; it only ever opens `<root>/source_data/**/*.gdt` for reading.

// The crate's clippy.toml keeps `src/` pure; this test crate is the one place that reads the environment and disk.
#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]
#![allow(clippy::print_stderr, reason = "the corpus numbers are the point of this test")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ap_gdt::derive::resolve_indexed;
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::lex::PropertyReader;
use ap_gdt::parse::{fold_key, parse_body};

fn gdts_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            gdts_under(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdt")) {
            out.push(p);
        }
    }
}

#[test]
fn corpus_indexes_and_parses_consistently() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let enc = GdtEncoding::western();
    let mut files = Vec::new();
    gdts_under(&Path::new(&root).join("source_data"), &mut files);
    files.sort();

    let started = Instant::now();
    let (mut assets_total, mut bytes_total, mut props_total, mut empty_files, mut derived) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut all = Vec::new();
    let mut index_time = std::time::Duration::ZERO;
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else { continue };
        bytes_total += bytes.len();
        let t = Instant::now();
        let assets = index(&bytes, enc);
        index_time += t.elapsed();
        if assets.is_empty() {
            empty_files += 1;
        }
        for a in &assets {
            assert!(
                a.body.start <= a.body.end && a.body.end <= bytes.len(),
                "{}: body out of bounds for {}",
                path.display(),
                a.name
            );
            assert!(
                a.header.start <= a.header.end && a.header.end <= bytes.len(),
                "{}: header out of bounds for {}",
                path.display(),
                a.name
            );
            let body = &bytes[a.body.clone()];
            let props = parse_body(body, enc);

            // Consistent with the raw reader: the same distinct keys, each holding its last value.
            let mut last: HashMap<String, String> = HashMap::new();
            for (k, v) in PropertyReader::new(body) {
                last.insert(fold_key(&enc.decode(k)).into_owned(), enc.decode(v).into_owned());
            }
            assert_eq!(props.len(), last.len(), "{}: {}", path.display(), a.name);
            for (k, v) in props.iter() {
                assert_eq!(
                    last.get(fold_key(k).as_ref()).map(String::as_str),
                    Some(v),
                    "{}: {} / {}",
                    path.display(),
                    a.name,
                    k
                );
            }
            props_total += props.len();
            derived += usize::from(a.kind.is_derived());
        }
        assets_total += assets.len();
        all.extend(assets);
    }
    let types = resolve_indexed(&all);
    assert_eq!(types.len(), all.len());
    let unknown = types.iter().filter(|t| **t == "unknown").count();
    eprintln!(
        "corpus: {} files ({} MiB), {} assets ({} derived, {} unknown type), {} props, {} files with no assets, index only {:?}, total with checks {:?}",
        files.len(),
        bytes_total >> 20,
        assets_total,
        derived,
        unknown,
        props_total,
        empty_files,
        index_time,
        started.elapsed()
    );
}
