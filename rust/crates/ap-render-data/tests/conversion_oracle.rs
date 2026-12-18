//! Differential test of the converters against Apex 0.4.4's C# ones and against APE's own cache (AP-DATA-55..81).
//!
//! The oracle (`rust/crates/ap-render-data/oracle`, `convert` mode) picks a sample of APE's cache files whose sources
//! are in the install, converts each source with the C# converters, and records the payload and whether it equals
//! APE's file. This converts the same sources in Rust and compares with both. It runs only when both variables are
//! set (the install is only read):
//!
//! ```text
//! dotnet run -c Release --project rust/crates/ap-render-data/oracle -- convert <BO3> <out> 300
//! APEX_TEST_BO3=<BO3> APEX_CONVERSION_ORACLE=<out> cargo test -p ap-render-data --release --test conversion_oracle -- --nocapture
//! ```
//!
//! Images that need BC1/BC3/BC6H/BC7 go through Intel's ISPC compressor, a native DLL this crate doesn't call: for
//! those, the levels handed to the compressor are compared with the C# ones (`<id>.pre`), and the compressed blocks
//! are replayed from the C# payload so the rest of the file (header, level layout) is still compared byte for byte.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::print_stderr, reason = "the match counts are the point of this test")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use ap_render_data::conversion::images::{self, ImageConversionSettings, IspcCompressor, IspcFormat};
use ap_render_data::conversion::{xanim, xmodel};
use ap_render_data::hashing::XModelLodParameters;
use ap_render_data::io::{DataError, DataResult, lz4_read_file};
use rayon::prelude::*;

struct Case {
    kind: String,
    id: String,
    status: String,
    csharp_vs_ape: String,
    csharp_ms: f64,
    ape: String,
    source: String,
    source2: String,
    params: HashMap<String, String>,
    decode_digest: String,
}

fn cases(dir: &Path) -> Vec<Case> {
    let text = std::fs::read_to_string(dir.join("cases.tsv")).expect("cases.tsv");
    text.lines()
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let params = f[8]
                .split(';')
                .filter(|kv| !kv.is_empty())
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    (k.to_string(), v.to_string())
                })
                .collect();
            Case {
                kind: f[0].into(),
                id: f[1].into(),
                status: f[2].into(),
                csharp_vs_ape: f[3].into(),
                csharp_ms: f[4].parse().unwrap_or(0.0),
                ape: f[5].into(),
                source: f[6].into(),
                source2: f[7].into(),
                params,
                decode_digest: f[9].into(),
            }
        })
        .collect()
}

/// Records the levels handed to the ISPC compressor and answers with the C# payload's blocks for that level.
struct ReplayIspc {
    csharp_levels: Vec<Vec<u8>>,
    seen: Mutex<Vec<u8>>,
}

impl IspcCompressor for ReplayIspc {
    fn compress(&self, _: IspcFormat, src: &[u8], width: usize, height: usize, bpp: usize, dst: &mut [u8]) -> DataResult<()> {
        let mut seen = self.seen.lock().map_err(|_| DataError::Invalid("poisoned".into()))?;
        let level = seen_levels(&seen);
        for v in [width as u32, height as u32, 8 * bpp as u32] {
            seen.extend_from_slice(&v.to_le_bytes());
        }
        seen.extend_from_slice(src);
        match self.csharp_levels.get(level) {
            Some(blocks) if blocks.len() == dst.len() => dst.copy_from_slice(blocks),
            _ => return Err(DataError::Invalid(format!("C# payload has no level {level} of {} bytes", dst.len()))),
        }
        Ok(())
    }
}

fn seen_levels(seen: &[u8]) -> usize {
    let mut p = 0;
    let mut n = 0;
    while p + 12 <= seen.len() {
        let w = u32::from_le_bytes([seen[p], seen[p + 1], seen[p + 2], seen[p + 3]]) as usize;
        let h = u32::from_le_bytes([seen[p + 4], seen[p + 5], seen[p + 6], seen[p + 7]]) as usize;
        let bpp = u32::from_le_bytes([seen[p + 8], seen[p + 9], seen[p + 10], seen[p + 11]]) as usize;
        p += 12 + w * h * bpp / 8;
        n += 1;
    }
    n
}

/// The level data of a v20 payload.
fn payload_levels(p: &[u8]) -> Vec<Vec<u8>> {
    let rd = |o: usize| p.get(o..o + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let n = rd(8);
    let mut at = 12;
    let mut out = Vec::new();
    for _ in 0..n {
        let size = rd(at) * rd(at + 4) * rd(at + 8) / 8;
        at += 12;
        out.push(p.get(at..at + size).map(<[u8]>::to_vec).unwrap_or_default());
        at += size;
    }
    out
}

fn fnv(data: &[f32]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, f| (h ^ u64::from(f.to_bits())).wrapping_mul(0x0000_0100_0000_01b3))
}

#[derive(Default)]
struct Outcome {
    rust_ok: bool,
    vs_csharp: bool,
    vs_ape: Option<bool>,
    decode_ok: Option<bool>,
    pre_ok: Option<bool>,
    ms: f64,
    error: String,
}

fn run_case(dir: &Path, c: &Case) -> Outcome {
    let mut o = Outcome::default();
    let start = Instant::now();
    let src = Path::new(&c.source);
    let mut pre = None;
    let result: DataResult<Vec<u8>> = match c.kind.as_str() {
        "xmesh" => xmodel::convert_xmesh(src, XModelLodParameters::default(), 100, None),
        "xbin" => xmodel::convert_xbin(src),
        "xanim" => {
            let p = |k: &str| c.params.get(k).map(String::as_str).unwrap_or("");
            let settings =
                xanim::XAnimSettings { kind: p("type").into(), looping: p("looping") == "1", use_bones: p("useBones") == "1", node: p("node").into() };
            xanim::convert_files(src, Path::new(&c.source2), &settings)
        }
        _ => {
            let dir_name = c.params.get("settings").cloned().unwrap_or_default();
            let face: usize = c.params.get("face").and_then(|f| f.parse().ok()).unwrap_or(0);
            match (ImageConversionSettings::parse_settings_directory(&dir_name), images::load_source(src)) {
                (Some(settings), Ok(img)) => {
                    o.decode_ok = Some(format!("{}x{}:{:016x}", img.width, img.height, fnv(&img.data)) == c.decode_digest);
                    let csharp = std::fs::read(dir.join("image").join(format!("{}.bin", c.id))).unwrap_or_default();
                    let ispc = ReplayIspc { csharp_levels: payload_levels(&csharp), seen: Mutex::new(Vec::new()) };
                    let r = images::convert_image(img, &settings, face, &c.source, &ispc);
                    let seen = ispc.seen.into_inner().unwrap_or_default();
                    if !seen.is_empty() || dir.join("image").join(format!("{}.pre", c.id)).is_file() {
                        let expected = std::fs::read(dir.join("image").join(format!("{}.pre", c.id))).unwrap_or_default();
                        pre = Some(seen == expected);
                    }
                    r
                }
                (None, _) => Err(DataError::Invalid(format!("unparsed settings folder {dir_name}"))),
                (_, Err(e)) => Err(e),
            }
        }
    };
    o.ms = start.elapsed().as_secs_f64() * 1000.0;
    o.pre_ok = pre;
    match result {
        Ok(bytes) => {
            o.rust_ok = true;
            let csharp = std::fs::read(dir.join(&c.kind).join(format!("{}.bin", c.id))).ok();
            o.vs_csharp = csharp.as_deref() == Some(bytes.as_slice());
            if !c.ape.is_empty() {
                o.vs_ape = Some(lz4_read_file(Path::new(&c.ape)).is_ok_and(|ape| ape == bytes));
            }
        }
        Err(e) => o.error = e.to_string(),
    }
    o
}

fn oracle_dir() -> Option<PathBuf> {
    // EXR sources are read by the install's OpenEXR DLL.
    images::set_install_root(Path::new(&std::env::var_os("APEX_TEST_BO3")?));
    std::env::var_os("APEX_CONVERSION_ORACLE").map(PathBuf::from).filter(|p| p.join("cases.tsv").is_file())
}

/// Converts every case of `kind` in Rust, prints the counts and returns the cases where Rust differs from C#.
fn check(kind: &str) -> Vec<String> {
    let Some(dir) = oracle_dir() else {
        eprintln!("APEX_TEST_BO3 / APEX_CONVERSION_ORACLE not set; skipped");
        return Vec::new();
    };
    let cases: Vec<Case> = cases(&dir).into_iter().filter(|c| c.kind == kind).collect();
    let outcomes: Vec<Outcome> = cases.par_iter().map(|c| run_case(&dir, c)).collect();
    let of: Vec<(&Case, &Outcome)> = cases.iter().zip(&outcomes).collect();
    let csharp_ok: Vec<&(&Case, &Outcome)> = of.iter().filter(|(c, _)| c.status == "ok").collect();
    let vs_csharp = csharp_ok.iter().filter(|(_, o)| o.vs_csharp).count();
    let with_ape: Vec<&(&Case, &Outcome)> = of.iter().filter(|(_, o)| o.vs_ape.is_some()).collect();
    let rust_ape = with_ape.iter().filter(|(_, o)| o.vs_ape == Some(true)).count();
    let csharp_ape = of.iter().filter(|(c, _)| c.csharp_vs_ape == "same").count();
    let pre: Vec<bool> = of.iter().filter_map(|(_, o)| o.pre_ok).collect();
    let decode: Vec<bool> = of.iter().filter_map(|(_, o)| o.decode_ok).collect();
    let rust_ms: f64 = of.iter().map(|(_, o)| o.ms).sum();
    let csharp_ms: f64 = of.iter().map(|(c, _)| c.csharp_ms).sum();
    eprintln!(
        "{kind}: {} cases; Rust = C# in {vs_csharp}/{}; Rust = APE in {rust_ape}/{} (C# = APE in {csharp_ape}){}{}; Rust {:.0} ms, C# {:.0} ms (sum)",
        of.len(),
        csharp_ok.len(),
        with_ape.len(),
        if pre.is_empty() { String::new() } else { format!("; ISPC input = C# in {}/{}", pre.iter().filter(|p| **p).count(), pre.len()) },
        if decode.is_empty() { String::new() } else { format!("; decode = WIC/OpenEXR in {}/{}", decode.iter().filter(|p| **p).count(), decode.len()) },
        rust_ms,
        csharp_ms,
    );
    let mut failures = Vec::new();
    for (c, o) in &of {
        let bad = (c.status == "ok" && !o.vs_csharp) || o.pre_ok == Some(false) || o.decode_ok == Some(false) || (c.status != "ok" && o.rust_ok);
        if bad {
            failures.push(format!("{} {} {} ({})", c.kind, c.id, c.source, if o.error.is_empty() { "bytes differ" } else { &o.error }));
        }
    }
    for f in failures.iter().take(40) {
        eprintln!("  {f}");
    }
    failures
}

#[test]
fn ap_data_59_60_61_64_xmesh_matches_csharp_and_ape() {
    let f = check("xmesh");
    assert!(f.is_empty(), "{} xmeshes differ from C#", f.len());
}

#[test]
fn ap_data_67_xbin_matches_csharp_and_ape() {
    let f = check("xbin");
    assert!(f.is_empty(), "{} xbins differ from C#", f.len());
}

#[test]
fn ap_data_70_72_xanim_matches_csharp_and_ape() {
    let f = check("xanim");
    assert!(f.is_empty(), "{} xanims differ from C#", f.len());
}

#[test]
fn ap_data_76_81_images_match_csharp_and_ape() {
    let f = check("image");
    assert!(f.is_empty(), "{} images differ from C#", f.len());
}
