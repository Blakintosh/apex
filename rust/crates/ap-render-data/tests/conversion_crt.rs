//! ap-render-data's transcription of msvcr110's `acosf`, `powf`, `log` and `exp` (conversion::crt_math) against the
//! DLL itself, over every input the converters can feed them (AP-DATA-63).
//!
//! The oracle's `crt-digests` mode writes msvcr110's results digested per 2^16 inputs (see oracle/CrtDigests.cs);
//! this recomputes the digests and compares. It runs only when `APEX_CRT_DIGESTS` names that folder:
//!
//! ```text
//! dotnet run -c Release --project rust/crates/ap-render-data/oracle -- crt-digests <dir>
//! APEX_CRT_DIGESTS=<dir> cargo test -p ap-render-data --release --test conversion_crt
//! ```

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::print_stderr, reason = "the match counts are the point of this test")]

use std::path::{Path, PathBuf};

use ap_render_data::conversion::crt_math;
use rayon::prelude::*;

const CHUNK_BITS: u32 = 16;

fn digests_dir() -> Option<PathBuf> {
    std::env::var_os("APEX_CRT_DIGESTS").map(PathBuf::from).filter(|p| p.is_dir())
}

fn read_digests(dir: &Path, name: &str) -> Vec<u64> {
    let bytes = std::fs::read(dir.join(name)).expect("digest file");
    bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes"))).collect()
}

/// Mismatching chunks (index, first input of the chunk).
fn compare(dir: &Path, name: &str, from: u64, to: u64, f: impl Fn(u64) -> u64 + Sync) -> Vec<(usize, u64)> {
    let expected = read_digests(dir, name);
    let chunks = ((to - from) + (1 << CHUNK_BITS) - 1) >> CHUNK_BITS;
    assert_eq!(expected.len() as u64, chunks, "{name}: chunk count");
    let bad: Vec<(usize, u64)> = (0..chunks as usize)
        .into_par_iter()
        .filter_map(|c| {
            let lo = from + ((c as u64) << CHUNK_BITS);
            let hi = to.min(lo + (1 << CHUNK_BITS));
            let mut d = 0xcbf2_9ce4_8422_2325u64;
            for i in lo..hi {
                d = (d ^ f(i)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            (d != expected[c]).then_some((c, lo))
        })
        .collect();
    eprintln!("{name}: {} of {chunks} chunks differ{}", bad.len(), bad.first().map(|b| format!(", first at input {:#x}", b.1)).unwrap_or_default());
    bad
}

fn exp_input(i: u64) -> f64 {
    let mut z = 0x5EED_u64.wrapping_add(i.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    -12.0 + 42.0 * ((z >> 11) as f64 * (1.0 / (1u64 << 53) as f64))
}

#[test]
fn ap_data_63_crt_math_equals_msvcr110_everywhere_the_converters_reach() {
    let Some(dir) = digests_dir() else {
        eprintln!("APEX_CRT_DIGESTS not set; skipped");
        return;
    };
    let f32_of = |b: u64| f32::from_bits(b as u32);
    let y1 = f32::from_bits(0x4019_999A);
    let y2 = f32::from_bits(0x3ED5_5555);
    let mut failures = 0;
    failures += compare(&dir, "acosf.bin", 0, 1 << 32, |b| u64::from(crt_math::acosf(f32_of(b)).to_bits())).len();
    failures += compare(&dir, "powf_2_4.bin", 0, 0x7F80_0001, |b| u64::from(crt_math::powf(f32_of(b), y1).to_bits())).len();
    failures += compare(&dir, "powf_1_2_4.bin", 0, 0x7F80_0001, |b| u64::from(crt_math::powf(f32_of(b), y2).to_bits())).len();
    failures += compare(&dir, "log.bin", 0x0080_0000, 0x7F80_0001, |b| crt_math::log(f64::from(f32_of(b))).to_bits()).len();
    failures += compare(&dir, "exp.bin", 0, 1 << 28, |i| crt_math::exp(exp_input(i)).to_bits()).len();
    assert_eq!(failures, 0, "chunks where ap-render-data's CRT maths differs from msvcr110");
}
