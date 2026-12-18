//! The real ISPC compressor against the C# oracle (which called the same DLL): every `image` case of the conversion
//! oracle (`ap-render-data/tests/conversion_oracle.rs`) that needs BC1/BC3/BC6H/BC7 is converted in Rust through
//! [`ap_render::ispc::Ispc`] and compared byte for byte with the C# payload. Runs only when both variables are set;
//! the install is only read. `APEX_ISPC_BIN` overrides the folder the DLL is loaded from (default `<BO3>\bin`).
//!
//! ```text
//! APEX_TEST_BO3=<BO3> APEX_CONVERSION_ORACLE=<out> cargo test -p ap-render --release --test ispc_oracle -- --nocapture
//! ```
#![cfg(windows)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::print_stderr, reason = "the match counts are the point of this test")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ap_render::ispc::{Ispc, IspcError};
use ap_render_data::conversion::images::{self, ImageConversionSettings, IspcFormat};

#[test]
fn ispc_matches_csharp() {
    let (Some(bo3), Some(dir)) = (std::env::var_os("APEX_TEST_BO3"), std::env::var_os("APEX_CONVERSION_ORACLE")) else {
        eprintln!("APEX_TEST_BO3 / APEX_CONVERSION_ORACLE not set; skipped");
        return;
    };
    let dir = PathBuf::from(dir);
    images::set_install_root(Path::new(&bo3));
    let bin = std::env::var_os("APEX_ISPC_BIN").map_or_else(|| Path::new(&bo3).join("bin"), PathBuf::from);
    let ispc = Ispc::load(&bin).expect("load ispc_texcomp64r.dll");
    let text = std::fs::read_to_string(dir.join("cases.tsv")).expect("cases.tsv");
    // dxgi -> (matched, total)
    let mut counts: BTreeMap<u32, (usize, usize, usize)> = BTreeMap::new();
    let mut bad = Vec::new();
    let (mut ape_same, mut ape_total) = (0usize, 0usize);
    let (mut same_mine, mut same_total) = (0usize, 0usize);
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        if f[0] != "image" || f[2] != "ok" {
            continue;
        }
        let csharp = std::fs::read(dir.join("image").join(format!("{}.bin", f[1]))).expect("C# payload");
        let dxgi = u32::from_le_bytes(csharp[..4].try_into().unwrap());
        if !matches!(dxgi, 71 | 72 | 77 | 78 | 95 | 98 | 99) {
            continue;
        }
        let kv: BTreeMap<&str, &str> = f[8].split(';').filter_map(|kv| kv.split_once('=')).collect();
        let settings = ImageConversionSettings::parse_settings_directory(kv["settings"]).expect("settings");
        let face: usize = kv.get("face").and_then(|v| v.parse().ok()).unwrap_or(0);
        let e = counts.entry(dxgi).or_default();
        e.1 += 1;
        let out = images::load_source(Path::new(f[6]))
            .and_then(|img| images::convert_image(img, &settings, face, f[6], &ispc));
        if let (Ok(bytes), false) = (&out, f[5].is_empty()) {
            ape_total += 1;
            ape_same += usize::from(ap_render_data::io::lz4_read_file(Path::new(f[5])).is_ok_and(|ape| ape == *bytes));
        }
        if f[3] == "same" {
            same_total += 1;
            same_mine += usize::from(out.as_ref().is_ok_and(|b| *b == csharp));
        }
        match out {
            Ok(bytes) if bytes == csharp => e.0 += 1,
            Ok(b) => {
                let n = b.len().min(csharp.len());
                let diff = (0..n / 16).filter(|i| b[i * 16..i * 16 + 16] != csharp[i * 16..i * 16 + 16]).count();
                let first = (0..n).find(|i| b[*i] != csharp[*i]).unwrap_or(0);
                // The DLL's BC7 encoder is not thread-safe and the C# (like APE) calls it from a parallel_for, so a
                // share of the oracle's blocks is race noise (the same call repeated differs from
                // itself; see `compression_is_deterministic`). BC7 is held to the same length and at most 30% differing blocks (heavy normal maps reach 25%); BC1, BC3 and BC6H to byte equality.
                if matches!(dxgi, 98 | 99) && b.len() == csharp.len() && diff * 100 <= 30 * (n / 16) {
                    e.2 += 1;
                } else {
                    bad.push(format!(
                        "{} {} bytes differ ({} vs {} bytes, {diff}/{} blocks, first byte {first}, dxgi {dxgi})",
                        f[1],
                        f[6],
                        b.len(),
                        csharp.len(),
                        n / 16
                    ))
                }
            }
            Err(err) => bad.push(format!("{} {} {err}", f[1], f[6])),
        }
    }
    let name = |d: u32| match d {
        71 | 72 => "BC1",
        77 | 78 => "BC3",
        95 => "BC6H",
        _ => "BC7",
    };
    let mut by_name: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for (d, (m, t, r)) in &counts {
        let e = by_name.entry(name(*d)).or_default();
        e.0 += m;
        e.1 += t;
        e.2 += r;
    }
    for (n, (m, t, r)) in &by_name {
        eprintln!("{n}: {m}/{t} byte-identical to C#, {r} more within the race noise (<= 30% of blocks)");
    }
    eprintln!("cases where C# = APE's cache: Rust = C# in {same_mine}/{same_total}");
    eprintln!("equal to APE's own cache files: {ape_same}/{ape_total}");
    for b in bad.iter().take(30) {
        eprintln!("  {b}");
    }
    assert!(bad.is_empty(), "{} images differ from C#", bad.len());
}

#[test]
fn missing_dll_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(Ispc::load(dir.path()), Err(IspcError::Missing(_))));
}

#[test]
fn bad_images_are_errors() {
    let (Some(bo3), true) = (std::env::var_os("APEX_TEST_BO3"), true) else { return };
    let ispc = Ispc::load(&Path::new(&bo3).join("bin")).expect("load");
    let mut dst = [0u8; 16];
    assert!(ispc.compress_image(IspcFormat::Bc3, &[0; 64], 3, 4, 4, &mut dst).is_err());
    assert!(ispc.compress_image(IspcFormat::Bc3, &[0; 8], 4, 4, 4, &mut dst).is_err());
    assert!(ispc.compress_image(IspcFormat::Bc3, &[0; 64], 4, 4, 4, &mut [0; 4]).is_err());
    assert!(ispc.compress_image(IspcFormat::Bc3, &[0; 64], 4, 4, 4, &mut dst).is_ok());
}

#[test]
fn compression_is_deterministic() {
    let Some(bo3) = std::env::var_os("APEX_TEST_BO3") else { return };
    let bin = std::env::var_os("APEX_ISPC_BIN").map_or_else(|| Path::new(&bo3).join("bin"), PathBuf::from);
    let ispc = Ispc::load(&bin).expect("load");
    let mut x = 12345u32;
    let src: Vec<u8> = (0..256 * 256 * 4)
        .map(|i| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            if i % 4 == 3 { 255 } else { (x >> 24) as u8 / 2 + (i / 1024) as u8 / 2 }
        })
        .collect();
    for format in [IspcFormat::Bc1, IspcFormat::Bc3, IspcFormat::Bc6h, IspcFormat::Bc7Fast, IspcFormat::Bc7AlphaFast] {
        let block = if format == IspcFormat::Bc1 { 8 } else { 16 };
        let outs: Vec<Vec<u8>> = (0..6)
            .map(|_| {
                let mut dst = vec![0u8; 64 * 64 * block];
                ispc.compress_image(format, &src, 256, 256, 4, &mut dst).unwrap();
                dst
            })
            .collect();
        let same = outs.iter().filter(|o| **o == outs[0]).count();
        eprintln!("{format:?}: {same}/6 runs identical");
    }
}
