//! Every entry of a real install's shader cache (read only): each `_deps` file parses, and each blob's DXBC
//! reflects. Skipped unless `APEX_TEST_BO3` names the install root. With `APEX_RENDER_DATA_ORACLE` naming the C#
//! oracle's dumps (`oracle-techsets`), the deps, reflection and constant reads of every entry are compared with what
//! the C# read, line for line. The dumps hold Activision's data, so they are not committed.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]
#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]
#![allow(clippy::print_stderr, reason = "the corpus numbers are the point of this test")]

mod techsets_support;

use std::fmt::Write as _;
use std::path::Path;

use ap_render_data::shaders::{DxbcReflection, read_cached_entry};
use techsets_support::{diff, dump_reflection, e, error_line};

fn sorted_names(dir: &Path, dirs: bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|x| x.file_type().is_ok_and(|t| t.is_dir() == dirs))
        .filter_map(|x| x.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

#[test]
fn every_cache_entry_reflects_like_the_csharp() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let cache = Path::new(&root).join("share").join("assetconvert").join("ToolsGfx").join("shaders_modtools").join("v14").join("f8");
    let mut out = String::new();
    let (mut entries, mut reflected, mut no_blob) = (0, 0, 0);
    let mut failures = Vec::new();
    let mut osg5 = Vec::new();
    for folder in sorted_names(&cache, true) {
        for file in sorted_names(&cache.join(&folder), false).into_iter().filter(|n| n.ends_with("_deps.lz4")) {
            entries += 1;
            osg5.push(false);
            let _ = writeln!(out, "#S\t{}/{}", e(&folder), e(&file));
            let (deps, dxbc) = match read_cached_entry(&cache.join(&folder).join(&file)) {
                Ok(x) => x,
                Err(err) => {
                    failures.push(format!("{folder}/{file}: {err}"));
                    let _ = writeln!(out, "D!\t{}", error_line(&err));
                    continue;
                }
            };
            let _ = writeln!(
                out,
                "D\t{}\t{}\t{}\t{}",
                e(&deps.root.path),
                deps.root.signature.to_digest_hex(),
                deps.includes.len(),
                deps.code_hash.to_file_name()
            );
            for i in &deps.includes {
                let _ = writeln!(out, "I\t{}\t{}", e(&i.path), i.signature.to_digest_hex());
            }
            let Some(dxbc) = dxbc else {
                no_blob += 1;
                out.push_str("NOBLOB\n");
                continue;
            };
            if let Some(last) = osg5.last_mut() {
                *last = has_chunk(&dxbc, b"OSG5");
            }
            match DxbcReflection::parse(&dxbc) {
                Ok(r) => {
                    reflected += 1;
                    dump_reflection(&mut out, &dxbc, &r);
                }
                Err(err) => {
                    failures.push(format!("{folder}/{file}: {err}"));
                    let _ = writeln!(out, "R!\tInvalidDataException\t{}", e(&err.0));
                }
            }
        }
    }
    eprintln!("shaders: {entries} cache entries, {reflected} reflected, {no_blob} without a blob");
    assert!(failures.is_empty(), "{} entries failed:\n{}", failures.len(), failures.join("\n"));

    let Ok(oracle) = std::env::var("APEX_RENDER_DATA_ORACLE") else { return };
    let want = std::fs::read_to_string(format!("{oracle}.shaders")).unwrap();
    // The C# read OSG5 (stream-out geometry shader) output signatures with OSGN's layout: garbage, or a throw for 7
    // entries. The port reads them (ap_rnd_fix_osg5_signatures), so those entries' outputs are left out of the
    // comparison, and a C# entry that threw is compared up to the throw.
    let (want, got, fixed) = without_osg5_outputs(&want, &out, &osg5);
    let d = diff(&want, &got, 40);
    assert!(d.is_empty(), "the shader cache reads differently from the C#:\n{}", d.join("\n"));
    eprintln!("shaders: every entry identical to the C# ({fixed} OSG5 entries the C# misread, read here)");
}

/// True when a container has a chunk tagged `tag`.
fn has_chunk(dxbc: &[u8], tag: &[u8; 4]) -> bool {
    let word = |at: usize| dxbc.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let count = word(28).unwrap_or(0);
    (0..count).any(|i| word(32 + 4 * i).and_then(|off| dxbc.get(off..off + 4)) == Some(&tag[..]))
}

fn sections(s: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for line in s.lines() {
        if line.starts_with("#S\t") || v.is_empty() {
            v.push(String::new());
        }
        if let Some(last) = v.last_mut() {
            last.push_str(line);
            last.push('\n');
        }
    }
    v
}

/// Both dumps with the OSG5 entries' `o` lines dropped (and a C# entry that threw cut at the throw, the Rust one at
/// the same place), and how many entries that touched.
fn without_osg5_outputs(want: &str, got: &str, osg5: &[bool]) -> (String, String, usize) {
    let (w, g) = (sections(want), sections(got));
    let strip = |s: &str| s.lines().filter(|l| !l.starts_with("o\t")).map(|l| format!("{l}\n")).collect::<String>();
    let (mut ws, mut gs, mut fixed) = (String::new(), String::new(), 0);
    for (i, (a, b)) in w.iter().zip(&g).enumerate() {
        if !osg5.get(i).copied().unwrap_or(false) {
            ws.push_str(a);
            gs.push_str(b);
            continue;
        }
        fixed += 1;
        let (a, b) = (strip(a), strip(b));
        match a.find("R!\t") {
            Some(at) => {
                ws.push_str(&a[..at]);
                gs.push_str(b.get(..at).unwrap_or(&b));
            }
            None => {
                ws.push_str(&a);
                gs.push_str(&b);
            }
        }
    }
    (ws, gs, fixed)
}
