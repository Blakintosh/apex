//! Float-image operations of APE's ImageProcessing.cpp (C# `ImageProcessing`, `FloatImage`; AP-DATA-77, AP-DATA-78),
//! operation for operation in single precision: every product and sum is rounded to float in the order the x64 SSE
//! code does it. Per-texel and per-row passes run in parallel; each output depends only on its inputs, so the result is
//! the same whatever the split.

// The arithmetic is written as APE's code evaluates it (operand order, `x * -1.0`, `!(a > b)` for NaN), so these
// lints' rewrites stay out.
#![allow(clippy::assign_op_pattern, clippy::neg_multiply, clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

use rayon::prelude::*;

use crate::conversion::crt_math;
use crate::io::{DataError, DataResult};

/// APE's `FloatImage`: `width × height × channels` floats, row-major, channels interleaved.
#[derive(Debug, Clone, PartialEq)]
pub struct FloatImage {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub data: Vec<f32>,
}

impl FloatImage {
    /// A zeroed image.
    pub fn new(width: usize, height: usize, channels: usize) -> Self {
        FloatImage { width, height, channels, data: vec![0.0; width * height * channels] }
    }
}

/// A level as stored in the cache: 8/16/32/64 bits per pixel, or block-compressed (the `bpp` field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedLevel {
    pub width: usize,
    pub height: usize,
    pub bits_per_pixel: u32,
    pub data: Vec<u8>,
}

fn f(bits: u32) -> f32 {
    f32::from_bits(bits)
}

// Constants exactly as stored in the exe.
const SRGB_LIN_THRESHOLD: u32 = 0x3D25_AEE6; // 0.04045
const SRGB_LIN_SCALE: u32 = 0x3D9E_8391; // 1/12.92
const SRGB_055: u32 = 0x3D61_47AE; // 0.055
const SRGB_INV_1055: u32 = 0x3F72_A76F; // 1/1.055
const SRGB_24: u32 = 0x4019_999A; // 2.4
const LIN_SRGB_THRESHOLD: u32 = 0x3B4D_2E1C; // 0.0031308
const LIN_SRGB_SCALE: u32 = 0x414E_B852; // 12.92
const LIN_SRGB_INV_GAMMA: u32 = 0x3ED5_5555; // 1/2.4
const LIN_SRGB_1055: u32 = 0x3F87_0A3D; // 1.055
const NORMAL_MIN_Z: u32 = 0x3B00_8081; // 1/510
const NORMAL_ENCODE: u32 = 0x3F00_8081; // 128/255
const ONE_THIRD: u32 = 0x3EAA_AAAB;
const LUM_R: f32 = 0.2126;
const LUM_G: f32 = 0.7152;
const LUM_B: f32 = 0.0722;

/// 0x140407520 (lambda 0x140409CB0): sRGB → linear on RGB.
pub fn srgb_to_linear(img: &mut FloatImage) {
    let n = img.channels;
    img.data.par_chunks_mut(n * 4096).for_each(|chunk| {
        for px in chunk.chunks_mut(n) {
            for v in px.iter_mut().take(3) {
                *v = if f(SRGB_LIN_THRESHOLD) > *v {
                    *v * f(SRGB_LIN_SCALE)
                } else {
                    crt_math::powf((*v + f(SRGB_055)) * f(SRGB_INV_1055), f(SRGB_24))
                };
            }
        }
    });
}

/// 0x1404078E0 (lambda 0x14040A070): linear → sRGB on RGB (4-channel images).
pub fn linear_to_srgb(img: &mut FloatImage) {
    img.data.par_chunks_mut(4 * 4096).for_each(|chunk| {
        for px in chunk.chunks_mut(4) {
            for v in px.iter_mut().take(3) {
                *v = if *v >= f(LIN_SRGB_THRESHOLD) {
                    crt_math::powf(*v, f(LIN_SRGB_INV_GAMMA)) * f(LIN_SRGB_1055) - f(SRGB_055)
                } else {
                    *v * f(LIN_SRGB_SCALE)
                };
            }
        }
    });
}

/// 0x140407600: premultiplied alpha, `rgb *= a`.
pub fn premultiply(img: &mut FloatImage) {
    img.data.par_chunks_mut(4 * 4096).for_each(|chunk| {
        for px in chunk.chunks_mut(4) {
            let a = px[3];
            for v in px.iter_mut().take(3) {
                *v *= a;
            }
        }
    });
}

/// 0x140406960 (scalar): one channel, `(g*0.5 + r*0.25) + b*0.25` of the raw (non-linearised) RGB.
pub fn to_scalar(img: &FloatImage) -> FloatImage {
    let data = img.data.par_chunks(4).map(|p| p[1] * 0.5 + p[0] * 0.25 + p[2] * 0.25).collect();
    FloatImage { width: img.width, height: img.height, channels: 1, data }
}

/// 0x140406B80: keeps the first `channels` channels (dualscalar keeps RG).
pub fn keep_channels(img: &FloatImage, channels: usize) -> FloatImage {
    let n = img.channels;
    let data = img.data.par_chunks(n).flat_map_iter(|p| p[..channels].to_vec()).collect();
    FloatImage { width: img.width, height: img.height, channels, data }
}

fn clamp_signed(v: f32) -> f32 {
    let mut r = if v - 1.0 < 0.0 { v } else { 1.0 };
    if -1.0 - v >= 0.0 {
        r = -1.0;
    }
    r
}

/// 0x140407440 (lambda 0x140409A30), normal-map preparation: `xyz = clamp(2v - 1, -1, 1)`, `z = max(z, 1/510)`,
/// `a = 0`, then normalise (`len ≤ 0 → 1`).
pub fn prepare_normals(img: &mut FloatImage) {
    let n = img.channels;
    img.data.par_chunks_mut(n * 4096).for_each(|chunk| {
        for px in chunk.chunks_mut(n) {
            let x = clamp_signed(px[0] * 2.0 - 1.0);
            let y = clamp_signed(px[1] * 2.0 - 1.0);
            let z = clamp_signed(px[2] * 2.0 - 1.0);
            let mut zc = if z - 1.0 < 0.0 { z } else { 1.0 };
            if f(NORMAL_MIN_Z) - z >= 0.0 {
                zc = f(NORMAL_MIN_Z);
            }
            let z = zc;
            if n > 3 {
                px[3] = 0.0;
            }
            let mut len = (x * x + y * y + z * z).sqrt();
            if -len >= 0.0 {
                len = 1.0;
            }
            let r = 1.0 / len;
            px[0] = x * r;
            px[1] = y * r;
            px[2] = z * r;
        }
    });
}

fn wrap(v: isize, n: usize, clamp: bool) -> usize {
    let n = n as isize;
    if clamp {
        return v.clamp(0, n - 1) as usize;
    }
    let mut v = v;
    while v < 0 {
        v += n;
    }
    while v > n - 1 {
        v -= n;
    }
    v as usize
}

/// 0x140407C90 and the second half of 0x140407E90 (lambdas 0x14040A610, 0x14040AA40): a 3x3 blur of a 3-channel
/// image with kernel `[w, 1-2w, w] ⊗ [w, 1-2w, w]`. Taps outside wrap, or clamp when `clamp_u` (columns) or `clamp_v`
/// (rows) is set; they accumulate row-major, `acc += (wx*wy)*v`.
pub fn blur3(src: &FloatImage, clamp_u: bool, clamp_v: bool, w: f32) -> FloatImage {
    let (wd, ht) = (src.width, src.height);
    let kw = [w, 1.0 - w * 2.0, w];
    let mut data = vec![0.0f32; wd * ht * 3];
    data.par_chunks_mut((wd * 3).max(1)).enumerate().for_each(|(y, row)| {
        for x in 0..wd {
            let mut acc = [0.0f32; 3];
            for (r, kr) in kw.iter().enumerate() {
                let yy = wrap(y as isize - 1 + r as isize, ht, clamp_v);
                for (c, kc) in kw.iter().enumerate() {
                    let xx = wrap(x as isize - 1 + c as isize, wd, clamp_u);
                    let wt = kc * kr;
                    let si = (yy * wd + xx) * 3;
                    for k in 0..3 {
                        acc[k] = wt * src.data[si + k] + acc[k];
                    }
                }
            }
            row[3 * x..3 * x + 3].copy_from_slice(&acc);
        }
    });
    FloatImage { width: wd, height: ht, channels: 3, data }
}

/// The first half of 0x140407E90 (lambda 0x14040A880): 2x2 box of a 3-channel image,
/// `(((upperLeft + upperRight) + lowerLeft) + lowerRight) * 0.25`.
pub fn box2(src: &FloatImage) -> FloatImage {
    let (sw, w, h) = (src.width, src.width >> 1, src.height >> 1);
    let mut data = vec![0.0f32; w * h * 3];
    data.par_chunks_mut((w * 3).max(1)).enumerate().for_each(|(y, row)| {
        let (up, lo) = (2 * y * sw * 3, (2 * y + 1) * sw * 3);
        for x in 0..w {
            let (u0, l0) = (up + 6 * x, lo + 6 * x);
            for c in 0..3 {
                let s = &src.data;
                row[3 * x + c] = (s[u0 + c] + s[u0 + 3 + c] + s[l0 + c] + s[l0 + 3 + c]) * 0.25;
            }
        }
    });
    FloatImage { width: w, height: h, channels: 3, data }
}

/// 0x140407720 (lambda 0x140409EA0), per level of a normal map: `t = clamp(1/|v| - 1, 0, 1/3)` of the blurred average
/// normal `v`, normalise the normal, `R,G = clamp01(n.xy * 128/255 + 128/255)`, `B = sqrt(t * 1.0 / (1/3))`; alpha
/// untouched (0).
pub fn apply_normal_variance(img: &mut FloatImage, variance: &FloatImage) {
    let n = img.channels;
    let clamp01 = |v: f32| if 1.0 > v { if 0.0 > v { 0.0 } else { v } } else { 1.0 };
    img.data.par_chunks_mut(n).zip(variance.data.par_chunks(3)).for_each(|(px, v)| {
        const STRENGTH: f32 = 1.0;
        let len_v = (v[1] * v[1] + v[0] * v[0] + v[2] * v[2]).sqrt();
        let e = 1.0 / len_v - 1.0;
        let mut t = if e - f(ONE_THIRD) >= 0.0 { f(ONE_THIRD) } else { e };
        if 0.0 - e >= 0.0 {
            t = 0.0;
        }
        let b = (t * STRENGTH / f(ONE_THIRD)).sqrt();
        let (mut x, mut y, z) = (px[0], px[1], px[2]);
        let mut len = (x * x + y * y + z * z).sqrt();
        if -len >= 0.0 {
            len = 1.0;
        }
        let r = 1.0 / len;
        x *= r;
        y = r * y;
        px[0] = clamp01(x * f(NORMAL_ENCODE) + f(NORMAL_ENCODE));
        px[1] = clamp01(y * f(NORMAL_ENCODE) + f(NORMAL_ENCODE));
        px[2] = b;
    });
}

fn lum(p: &[f32; 5]) -> f32 {
    p[1] * LUM_G + p[0] * LUM_R + p[2] * LUM_B
}

/// 0x1404081E0 (lambda 0x14040B060): the 2x2 weighted average mip filter. Weights per mip mode: 0 avg = 1;
/// 1 lum = `(g*0.7152 + r*0.2126) + b*0.0722`; 2 alpha and 5 punch-through = a; 3 = lum*a; 4 max = 1 for the texel
/// whose key (lum, or channel 0 of a 1-channel image) is strictly greater than the other three, else 0. Images with
/// fewer than 4 channels use alpha 1 (and replicate channel 0 into the missing RGB for the luminance).
/// `out = (((w0*p00 + w1*p01) + w2*p10) + w3*p11) * inv`, `inv = sum > 0 ? 1/sum : sum`.
pub fn downsample(src: &FloatImage, mip_mode: u32) -> DataResult<FloatImage> {
    if mip_mode > 5 {
        return Err(DataError::Invalid(format!("Unknown mipMode {mip_mode}")));
    }
    let (n, sw, w, h) = (src.channels, src.width, src.width >> 1, src.height >> 1);
    let mut data = vec![0.0f32; w * h * n];
    data.par_chunks_mut((w * n).max(1)).enumerate().for_each(|(y, row)| {
        let (r0, r1) = (2 * y * sw, (2 * y + 1) * sw);
        for x in 0..w {
            let mut p = [[0.0f32; 5]; 4];
            for c in 0..n {
                p[0][c] = src.data[(r0 + 2 * x) * n + c];
                p[1][c] = src.data[(r0 + 2 * x + 1) * n + c];
                p[2][c] = src.data[(r1 + 2 * x) * n + c];
                p[3][c] = src.data[(r1 + 2 * x + 1) * n + c];
            }
            let mut wt;
            if n >= 4 {
                wt = [p[0][3], p[1][3], p[2][3], p[3][3]];
            } else {
                for q in &mut p {
                    for c in n..3 {
                        q[c] = q[0];
                    }
                    q[3] = 1.0;
                }
                wt = [1.0; 4];
            }
            match mip_mode {
                0 => wt = [1.0; 4],
                1 => wt = [lum(&p[0]), lum(&p[1]), lum(&p[2]), lum(&p[3])],
                3 => {
                    for k in 0..4 {
                        wt[k] = lum(&p[k]) * wt[k];
                    }
                }
                4 => {
                    let mut k = 0;
                    if n > 1 {
                        k = 4;
                        for q in &mut p {
                            q[4] = lum(q);
                        }
                    }
                    let (a, b, c, e) = (p[0][k], p[1][k], p[2][k], p[3][k]);
                    let one = |t: bool| if t { 1.0 } else { 0.0 };
                    wt = [
                        one(a > b && a > c && a > e),
                        one(b > a && b > c && b > e),
                        one(c > b && c > a && c > e),
                        if e <= b || e <= c || e <= a { 0.0 } else { 1.0 },
                    ];
                }
                _ => {}
            }
            let sum = wt[0] + wt[1] + wt[2] + wt[3];
            let inv = if sum > 0.0 { 1.0 / sum } else { sum };
            for c in 0..n {
                row[x * n + c] = (wt[0] * p[0][c] + wt[1] * p[1][c] + wt[2] * p[2][c] + wt[3] * p[3][c]) * inv;
            }
        }
    });
    Ok(FloatImage { width: w, height: h, channels: n, data })
}

/// 0x140406E10: transpose (square images).
pub fn transpose(img: &mut FloatImage) {
    let (n, w) = (img.channels, img.width);
    for y in 1..w {
        for x in 0..y {
            for c in 0..n {
                img.data.swap((y * w + x) * n + c, (x * w + y) * n + c);
            }
        }
    }
}

/// 0x140407020: mirrors each row.
pub fn flip_x(img: &mut FloatImage) {
    let (n, w, h) = (img.channels, img.width, img.height);
    for y in 0..h {
        for x in 0..w / 2 {
            for c in 0..n {
                img.data.swap((y * w + x) * n + c, (y * w + w - 1 - x) * n + c);
            }
        }
    }
}

/// 0x140407230: mirrors each column.
pub fn flip_y(img: &mut FloatImage) {
    let (n, w, h) = (img.channels, img.width, img.height);
    for y in 0..h / 2 {
        for x in 0..w {
            for c in 0..n {
                img.data.swap((y * w + x) * n + c, ((h - 1 - y) * w + x) * n + c);
            }
        }
    }
}

/// The per-face orientation fix applied right after loading a cube face (inside 0x1403ED1F0).
pub fn orient_cube_face(img: &mut FloatImage, face: usize) {
    match face {
        0 | 4 | 5 => transpose(img),
        1 => {
            transpose(img);
            flip_x(img);
            flip_y(img);
        }
        2 => flip_y(img),
        3 => flip_x(img),
        _ => {}
    }
}

/// 0x1404079C0: 0 = every alpha ≥ 1; 1 = the only non-opaque texels are black with a ≤ 0; 2 = anything else.
pub fn compute_alpha_type(img: &FloatImage) -> u32 {
    let mut result = 0;
    for px in img.data.as_chunks::<4>().0 {
        let a = px[3];
        if a < 1.0 {
            if a <= 0.0 && px[0] <= 0.0 && px[1] <= 0.0 && px[2] <= 0.0 {
                result = 1;
            } else {
                return 2;
            }
        }
    }
    result
}

/// 0x140408370 (lambda 0x14040ACB0): `(int)(clamp01(v) * 255 + 0.5)` per channel, bpp = 8 × channels.
pub fn to_unorm8(img: &FloatImage) -> PackedLevel {
    let data = img
        .data
        .par_iter()
        .map(|&v| {
            (v.clamp(0.0, 1.0) * 255.0 + 0.5) as i32 as u8
        })
        .collect();
    PackedLevel { width: img.width, height: img.height, bits_per_pixel: 8 * img.channels as u32, data }
}

/// 0x140408560 (lambda 0x14040ADA0): R10G10B10A2, `(int)(clamp01(v)*1023 + 0.5)`, alpha `*3`.
pub fn to_r10g10b10a2(img: &FloatImage) -> PackedLevel {
    let c = |v: f32| v.clamp(0.0, 1.0);
    let data = img
        .data
        .par_chunks(img.channels)
        .flat_map_iter(|s| {
            let a = (c(s[3]) * 3.0 + 0.5) as i32 as u32;
            let b = (c(s[2]) * 1023.0 + 0.5) as i32 as u32;
            let g = (c(s[1]) * 1023.0 + 0.5) as i32 as u32;
            let r = (c(s[0]) * 1023.0 + 0.5) as i32 as u32;
            ((a << 30) | (b << 20) | (g << 10) | r).to_le_bytes()
        })
        .collect();
    PackedLevel { width: img.width, height: img.height, bits_per_pixel: 32, data }
}

/// 0x140408780 (lambda 0x14040AEF0): R16G16B16A16_FLOAT through APE's truncating float → half (0x140427BE0).
/// 1 channel → (v,v,v,1), 2 → (r,g,0,1), 3 → (r,g,b,1).
pub fn to_half4(img: &FloatImage) -> PackedLevel {
    let data = img
        .data
        .par_chunks(img.channels)
        .flat_map_iter(|s| {
            let p = match s.len() {
                1 => [s[0], s[0], s[0], 1.0],
                2 => [s[0], s[1], 0.0, 1.0],
                3 => [s[0], s[1], s[2], 1.0],
                _ => [s[0], s[1], s[2], s[3]],
            };
            p.into_iter().flat_map(|v| float_to_half_trunc(v).to_le_bytes())
        })
        .collect();
    PackedLevel { width: img.width, height: img.height, bits_per_pixel: 64, data }
}

/// 0x140427BE0: `e = clamp(exp8 - 112, 0, 30)`; the mantissa truncated (`bits >> 13`), kept even when the exponent
/// underflows; an exponent overflow gives mantissa 0x3FF (65504).
pub fn float_to_half_trunc(v: f32) -> u16 {
    let bits = v.to_bits();
    let e = ((bits >> 23) & 0xFF) as i32 - 112;
    let ec = e.clamp(0, 30) as u32;
    let sign = (bits >> 16) & 0x8000;
    let h = if e <= 30 { sign | ((bits >> 13) & 0x3FF) | (ec << 10) } else { sign | (ec << 10) | 0x3FF };
    h as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_78_half_and_unorm_packing() {
        assert_eq!(float_to_half_trunc(1.0), 0x3C00);
        assert_eq!(float_to_half_trunc(-2.0), 0xC000);
        assert_eq!(float_to_half_trunc(1.0e9), 0x7BFF);
        assert_eq!(float_to_half_trunc(0.0), 0);
        let img = FloatImage { width: 2, height: 1, channels: 1, data: vec![-1.0, 0.5] };
        assert_eq!(to_unorm8(&img).data, vec![0, 128]);
        let rgba = FloatImage { width: 1, height: 1, channels: 4, data: vec![1.0, 0.0, 0.5, 1.0] };
        assert_eq!(to_r10g10b10a2(&rgba).data, ((3u32 << 30) | (512 << 20) | 1023).to_le_bytes().to_vec());
    }

    #[test]
    fn ap_data_77_cube_orientation_and_alpha_type() {
        let mut img = FloatImage { width: 2, height: 2, channels: 1, data: vec![1.0, 2.0, 3.0, 4.0] };
        orient_cube_face(&mut img, 0);
        assert_eq!(img.data, vec![1.0, 3.0, 2.0, 4.0]);
        orient_cube_face(&mut img, 3);
        assert_eq!(img.data, vec![3.0, 1.0, 4.0, 2.0]);
        let opaque = FloatImage { width: 1, height: 1, channels: 4, data: vec![0.2, 0.2, 0.2, 1.0] };
        let punch = FloatImage { width: 2, height: 1, channels: 4, data: vec![0.2, 0.2, 0.2, 1.0, 0.0, 0.0, 0.0, 0.0] };
        let blend = FloatImage { width: 1, height: 1, channels: 4, data: vec![0.2, 0.2, 0.2, 0.5] };
        assert_eq!([compute_alpha_type(&opaque), compute_alpha_type(&punch), compute_alpha_type(&blend)], [0, 1, 2]);
    }

    #[test]
    fn ap_data_78_mip_max_picks_the_strict_winner() -> DataResult<()> {
        let img = FloatImage { width: 2, height: 2, channels: 1, data: vec![0.1, 0.9, 0.3, 0.2] };
        assert_eq!(downsample(&img, 4)?.data, vec![0.9]);
        assert_eq!(downsample(&img, 0)?.data, vec![(0.1f32 + 0.9 + 0.3 + 0.2) * 0.25]);
        Ok(())
    }
}
