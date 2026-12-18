//! The C runtime maths APE calls, as `msvcr110.dll` computes it (C# `CrtMath`, AP-DATA-63).
//!
//! APE imports `acosf`, `log`, `exp` and `powf` from the Visual C++ 2012 runtime. Transcendentals differ in the last
//! bit between CRTs: against the ucrt Rust links, msvcr110 differs on 85,182 `acosf` inputs in [-1, 1], about 0.004%
//! of `powf(x, 2.4)` and `powf(x, 1/2.4)`, 34 float-valued `log` inputs and 0.45% of `exp` samples (the oracle's `crt`
//! mode measures this). Converted bytes depend on those bits, so this is msvcr110's code (AMD's libm, x64 SSE2)
//! transcribed instruction by instruction from the DLL, with its tables in [`super::crt_tables`]. C# 0.4.4 calls the
//! DLL itself when the runtime is installed; this needs no DLL and no FFI.
//!
//! Each function is exact on the paths the converters reach. Inputs outside them (negative or zero `log`, `powf` of a
//! negative or zero base, results that overflow or go denormal in `exp`) fall back to std, which gets the special
//! values right but may differ from msvcr110 in errno-adjacent corner cases nobody converts.

use super::crt_tables::{
    EXP_TWO_TO_JBY64, EXP_TWO_TO_JBY64_HEAD, EXP_TWO_TO_JBY64_TAIL, LOG_256_LEAD, LOG_256_TAIL, LOG_F_INV, POWF_F_INV,
    POWF_LOG, POWF_TWO_TO_JBY32,
};

fn d(bits: u64) -> f64 {
    f64::from_bits(bits)
}

fn f(bits: u32) -> f32 {
    f32::from_bits(bits)
}

/// `cvtpd2dq`: round to nearest, ties to even (the default MXCSR mode).
fn cvtpd2dq(x: f64) -> i32 {
    x.round_ties_even() as i32
}

/// msvcr110 `acosf` (0x18007FAA0).
pub fn acosf(x: f32) -> f32 {
    let ux = x.to_bits();
    let ax = ux & 0x7fff_ffff;
    let xexp = ((ux >> 23) & 0xff) as i32 - 127;
    let negative = ux & 0x8000_0000 != 0;
    if ax > 0x7f80_0000 {
        return f(ux | 0x0040_0000);
    }
    if xexp < -26 {
        return f(0x3fc9_0fdb);
    }
    if xexp >= 0 {
        return if x == 1.0 {
            0.0
        } else if x == -1.0 {
            f(0x4049_0fdb)
        } else {
            f(0xffc0_0000)
        };
    }
    let (c1, c2, c3, c4, c5, c6) = (f(0xbc5b_3fe1), f(0x3b81_ce6b), f(0x3d67_8bdd), f(0x3e3c_94dc), f(0x3f8d_6fa5), f(0x3f56_1f0d));
    let tail = d(0x3c91_a626_3314_5c07);
    let transform = xexp >= -1;
    let mut y = f(ax);
    let mut s = 0.0f32;
    let r = if transform {
        let r = (1.0 - y) * 0.5;
        s = r.sqrt();
        y = s;
        r
    } else {
        y * y
    };
    let mut t = c1 - r * c2;
    t *= r;
    t -= c3;
    t *= r;
    t += c4;
    t *= r;
    let u = t / (c5 - r * c6);
    if transform {
        if negative {
            let v = (f64::from(u * y) - tail) + f64::from(s);
            (d(0x4009_21fb_5444_2d18) - v * 2.0) as f32
        } else {
            let s1 = f(s.to_bits() & 0xffff_0000);
            let c = (r - s1 * s1) / (s1 + s);
            (c * 2.0 + (y * 2.0) * u) + s1 * 2.0
        }
    } else {
        let v = f64::from(x) - (tail - f64::from(u * x));
        (d(0x3ff9_21fb_5444_2d18) - v) as f32
    }
}

/// msvcr110 `log` (0x180083670, AMD `log_amd`).
pub fn log(x: f64) -> f64 {
    let bits = x.to_bits();
    if x.is_nan() || x.is_infinite() || x <= 0.0 || bits >> 52 == 0 {
        // Specials, zero, negatives and denormals: not reached by the converters.
        return x.ln();
    }
    let xexp = f64::from(((bits >> 52) as i64 - 1023) as i32);
    let r = x - 1.0;
    if r.abs() < d(0x3fb0_0000_0000_0000) {
        // Near one: log(x) = 2 atanh(r / (2 + r)).
        let u = r / (d(0x4000_0000_0000_0000) + r);
        let ru = r * u;
        let u2 = u + u;
        let v = u2 * u2;
        let a = d(0x3f89_9999_99ba_c6d4) * v + d(0x3fb5_5555_5555_54e6);
        let b = d(0x3f3c_8034_c85d_fff0) * v + d(0x3f62_4923_07f1_519f);
        let v3 = v * u2;
        let a = a * v3;
        let v7 = (v3 * v3) * u2;
        let b = b * v7;
        return r + ((a + b) - ru);
    }
    let rounded = (bits & 0x000f_f000_0000_0000) + ((bits & 0x0000_0800_0000_0000) << 1);
    let idx = (rounded >> 44) as usize;
    let f2 = d((bits & 0x000f_ffff_ffff_ffff) | 0x3fe0_0000_0000_0000);
    let f1 = d(rounded | 0x3fe0_0000_0000_0000);
    let u = (f1 - f2) * d(LOG_F_INV[idx]);
    let u2 = u * u;
    let a = (d(0x3fc5_5555_5555_5555) * u + d(0x3fc9_9999_9999_999a)) * u + d(0x3fd0_0000_0000_0000);
    let b = (d(0x3fd5_5555_5555_5555) * u + d(0x3fe0_0000_0000_0000)) * u2 + u;
    let poly = b + a * (u2 * u2);
    let m = d(0x3e6e_fa39_ef35_793c) * xexp - poly;
    let lo = d(LOG_256_TAIL[idx]) + m;
    let hi = d(LOG_256_LEAD[idx]) + d(0x3fe6_2e42_e000_0000) * xexp;
    hi + lo
}

/// msvcr110 `exp` (0x180082560, AMD `exp_amd`).
pub fn exp(x: f64) -> f64 {
    let bits = x.to_bits();
    if x.is_nan() || x.is_infinite() {
        return x.exp();
    }
    if (bits & 0x7fff_ffff_ffff_ffff) < 0x3c00_0000_0000_0000 {
        return 1.0;
    }
    let scaled = d(0x4057_1547_652b_82fe) * x;
    if scaled > d(0x40f0_0000_0000_0000) || scaled <= d(0xc0f0_cc00_0000_0000) {
        return x.exp();
    }
    let n = cvtpd2dq(scaled);
    let nf = f64::from(n);
    let j = (n & 63) as usize;
    let m = (n - (n & 63)) >> 6;
    if m <= -1022 || m >= 1024 {
        // Denormal or almost-infinite results: not reached by the converters.
        return x.exp();
    }
    let r1 = x - d(0x3f86_2e42_fefa_0000) * nf;
    let r2 = nf * d(0xbd1c_f79a_bc9e_3b39);
    let r = r1 + r2;
    let r2_ = r * r;
    let r3 = r2_ * r;
    let r5 = r2_ * r3;
    let p0 = (0.5 * r + 1.0) * r;
    let p1 = (d(0x3fa5_5555_5555_5555) * r + d(0x3fc5_5555_5555_5555)) * r3;
    let p2 = (d(0x3f56_c16c_16c1_6c17) * r + d(0x3f81_1111_1111_1111)) * r5;
    let p = p0 + (p1 + p2);
    let t = ((p * d(EXP_TWO_TO_JBY64[j])) + d(EXP_TWO_TO_JBY64_TAIL[j])) + d(EXP_TWO_TO_JBY64_HEAD[j]);
    t * d(((m + 1023) as u64) << 52)
}

/// msvcr110 `powf` (0x180084E50, AMD `powf_amd`): `log2` and `exp2` in double over 129- and 32-entry tables.
pub fn powf(x: f32, y: f32) -> f32 {
    let (ux, uy) = (x.to_bits(), y.to_bits());
    if uy & 0x7fff_ffff == 0 || uy == 0x3f80_0000 || ux & 0x8000_0000 != 0 || ux == 0 {
        return x.powf(y);
    }
    if ux == 0x3f80_0000 {
        return 1.0;
    }
    if ux & 0x7f80_0000 == 0x7f80_0000 || (uy & 0x7f80_0000) as i32 > 0x4f00_0000 || ((uy & 0x7f80_0000) as i32) < 0x2e80_0000 {
        return x.powf(y);
    }
    let yd = f64::from(y);
    let xd = f64::from(x);
    let bits = xd.to_bits();
    let xexp = f64::from(((bits >> 52) as i64 - 1023) as i32);
    let rounded = (bits & 0x000f_e000_0000_0000) + ((bits & 0x0000_1000_0000_0000) << 1);
    let idx = (rounded >> 45) as usize;
    let f2 = d((bits & 0x000f_ffff_ffff_ffff) | 0x3fe0_0000_0000_0000);
    let f1 = d(rounded | 0x3fe0_0000_0000_0000);
    let u = (f1 - f2) * d(POWF_F_INV[idx]);
    let u3 = (u * u) * u;
    let a = (0.25 * u + d(0x3fd5_5555_5555_5555)) * u3;
    let b = (0.5 * u + 1.0) * u;
    let logx = (d(POWF_LOG[idx]) - (b + a)) + d(0x3fe6_2e42_fefa_39ef) * xexp;
    let w = logx * yd;
    let scaled = d(0x4047_1547_652b_82fe) * w;
    if scaled >= 4096.0 {
        return f32::INFINITY;
    }
    if scaled < -4768.0 {
        return 0.0;
    }
    let n = cvtpd2dq(scaled);
    let j = (n & 31) as usize;
    let m = (n - (n & 31)) >> 5;
    let r = w - d(0x3f96_2e42_fefa_39ef) * f64::from(n);
    let r3 = (r * r) * r;
    let p = (0.5 * r + 1.0) * r + (d(0x3fa5_5555_5555_5555) * r + d(0x3fc5_5555_5555_5555)) * r3;
    let t = d(POWF_TWO_TO_JBY32[j]);
    ((p * t + t) * d(((m + 1023) as u64) << 52)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values msvcr110 gives where ucrt differs (from the oracle's `crt` report), plus the specials.
    #[test]
    fn ap_data_63_msvcr110_where_ucrt_differs() {
        assert_eq!(acosf(f32::from_bits(0x3E01_750D)).to_bits(), 1_069_078_043);
        assert_eq!(acosf(f32::from_bits(0x3E05_6B57)).to_bits(), 1_069_045_316);
        assert_eq!(powf(f32::from_bits(0x2800_6641), f32::from_bits(0x4019_999A)).to_bits(), 118_760_179);
        assert_eq!(powf(f32::from_bits(0x0000_4BA8), f32::from_bits(0x3ED5_5555)).to_bits(), 593_940_500);
        assert_eq!(log(f64::from(f32::from_bits(0x45FB_4A28))).to_bits(), 4_621_251_856_706_447_697);
        assert_eq!(log(f64::from(f32::from_bits(0x3E49_BA22))).to_bits(), 13_833_367_206_293_897_110);
        assert_eq!(acosf(1.0), 0.0);
        assert_eq!(acosf(-1.0), std::f32::consts::PI);
        assert!(acosf(1.5).is_nan());
        assert_eq!(powf(1.0, 2.4), 1.0);
        assert_eq!(exp(0.0), 1.0);
    }
}
