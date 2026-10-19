//! A quick bake of a sky's light probe, for an SSI APE never baked into `assetviewer.led` (any skybox in the preview).
//!
//! The sky is drawn into six 90° faces from the origin with the preview's own renderer, read back from the HDR lit
//! buffer, and turned into what an LED probe holds, in the LED's layout and formats (lighting_data.md 2):
//! - `globalProbeExposure` P: the luminance of the sky's average radiance. The HDR buffer holds radiance divided by
//!   the frame's exposure, so P = luminance(average) × that exposure (APE's four presets: within 3% of their LED).
//! - `avgGlobalProbeColor`: the average radiance over its luminance (the presets: within 2%).
//! - The ambient cube (t46–t48): irradiance in ±X, ±Y, ±Z over the average radiance, channel by channel (the LED's
//!   arrays sit around 1), the same in every voxel. APE's bake sees the asset viewer's ground bounce the sky; here a
//!   grey ground of [`GROUND_ALBEDO`] stands in below the horizon.
//! - The reflection cube (t51): the sky's radiance over the luminance of the average, so it keeps the sky's colour
//!   (no ground: the LED's reflections are dark below the horizon), prefiltered per mip with a GGX lobe, sampled with
//!   the world direction (BO3's Z up is the cube's +Z face). A chrome sphere under each preset's own sky baked this
//!   way averages within 1/255 (Morning) to 8/255 (Day) of the LED's; the rest is the asset viewer map around APE's
//!   probe, which a sky alone can't know.
//!
//! Both are BC6H, encoded with the install's ISPC compressor.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use ap_render_data::conversion::images::{IspcCompressor, IspcFormat};
use ap_render_data::lighting::{LedProbeConfig, LedProbeState};
use rayon::prelude::*;
use viewport::{Gpu, render_offscreen};

use crate::gpu::unpack_r11g11b10;
use crate::renderer::PreviewRenderer;
use crate::scene::{PreviewCamera, angle_vectors};

/// The capture's face size.
pub const CAPTURE_SIZE: u32 = 128;
/// The ground under the horizon: a grey that bounces the sky above it.
pub const GROUND_ALBEDO: f32 = 0.3;
/// A reflection mip's GGX roughness is (mip / (mips − 1)) to this power: the closest of 0.5–3 to the LED's
/// reflections (a chrome sphere under the four presets' own skies).
const ROUGHNESS_CURVE: f32 = 1.5;
/// Samples per texel of a prefiltered reflection mip.
const LOBE_SAMPLES: u32 = 48;

type Rgb = [f32; 3];

/// Horizontal FOV giving a square 90° face (the preview's FOV is horizontal at 16:9).
fn face_fov() -> f32 {
    2.0 * (16.0f32 / 9.0).atan().to_degrees()
}

/// (pitch, yaw) of the six capture cameras: +X, +Y, −X, −Y, up, down.
const CAMERAS: [(f32, f32); 6] = [(0.0, 0.0), (0.0, 90.0), (0.0, 180.0), (0.0, 270.0), (-90.0, 0.0), (90.0, 0.0)];

/// The sky in six faces of linear HDR radiance (the frame's units), each with a box-filtered pyramid.
pub struct SkyCapture {
    axes: [([f32; 3], [f32; 3], [f32; 3]); 6],
    /// `[face][level]`: square images, level 0 at [`CAPTURE_SIZE`].
    levels: Vec<Vec<(u32, Vec<Rgb>)>>,
}

impl SkyCapture {
    /// Draws the renderer's sky (no model) from the origin into six faces and reads them back.
    pub fn capture(renderer: &mut PreviewRenderer, gpu: &Gpu) -> Result<SkyCapture> {
        renderer.model = None;
        renderer.pose = None;
        let n = CAPTURE_SIZE;
        let mut levels = Vec::new();
        for &(pitch, yaw) in &CAMERAS {
            renderer.camera = PreviewCamera { position: [0.0; 3], pitch, yaw, roll: 0.0, fov: face_fov() };
            render_offscreen(gpu, renderer, (n, n), 1.0, Duration::ZERO)?;
            let img = renderer.read_hdr(gpu)?;
            let mut face = Vec::with_capacity((n * n) as usize);
            for y in 0..n as usize {
                for x in 0..n as usize {
                    let o = y * img.row_pitch as usize + x * 4;
                    let (r, g, b) = unpack_r11g11b10(u32::from_le_bytes(img.data[o..o + 4].try_into()?));
                    face.push([r, g, b]);
                }
            }
            levels.push(pyramid(n, face));
        }
        Ok(SkyCapture { axes: CAMERAS.map(|(p, y)| angle_vectors(p, y, 0.0)), levels })
    }

    /// The radiance towards `d` (unit) at pyramid level `lod` (bilinear within the level).
    fn radiance(&self, d: [f32; 3], lod: f32) -> Rgb {
        let (face, (f, r, u)) = self.axes.iter().enumerate().max_by(|a, b| dot(d, a.1.0).total_cmp(&dot(d, b.1.0))).map(|(i, a)| (i, *a)).unwrap_or((0, self.axes[0]));
        let z = dot(d, f).max(1e-6);
        let (x, y) = (dot(d, r) / z, dot(d, u) / z);
        let levels = &self.levels[face];
        let l0 = (lod.max(0.0) as usize).min(levels.len() - 1);
        let l1 = (l0 + 1).min(levels.len() - 1);
        let t = (lod.max(0.0) - l0 as f32).clamp(0.0, 1.0);
        let a = bilinear(&levels[l0], x, y);
        if t == 0.0 || l0 == l1 {
            return a;
        }
        let b = bilinear(&levels[l1], x, y);
        [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
    }

    /// Integrates `f(direction, radiance, solid angle)` over every texel of level 0.
    fn for_each_texel(&self, mut f: impl FnMut([f32; 3], Rgb, f32)) {
        for (face, (fw, r, u)) in self.axes.iter().enumerate() {
            let (n, texels) = &self.levels[face][0];
            for py in 0..*n {
                for px in 0..*n {
                    let x = (px as f32 + 0.5) / *n as f32 * 2.0 - 1.0;
                    let y = 1.0 - (py as f32 + 0.5) / *n as f32 * 2.0;
                    let d = normalize([0, 1, 2].map(|k| fw[k] + x * r[k] + y * u[k]));
                    let dw = 4.0 / (*n * *n) as f32 / (1.0 + x * x + y * y).powf(1.5);
                    f(d, texels[(py * n + px) as usize], dw);
                }
            }
        }
    }
}

/// A box-filtered pyramid of a square image, down to 1×1.
fn pyramid(n: u32, face: Vec<Rgb>) -> Vec<(u32, Vec<Rgb>)> {
    let mut levels = vec![(n, face)];
    while levels.last().is_some_and(|(s, _)| *s > 1) {
        let (s, src) = levels.last().map(|(s, v)| (*s, v.clone())).unwrap_or_default();
        let h = s / 2;
        let mut out = Vec::with_capacity((h * h) as usize);
        for y in 0..h {
            for x in 0..h {
                let at = |dx: u32, dy: u32| src[((2 * y + dy) * s + 2 * x + dx) as usize];
                let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                out.push([0, 1, 2].map(|k| (a[k] + b[k] + c[k] + d[k]) * 0.25));
            }
        }
        levels.push((h, out));
    }
    levels
}

/// `(x, y)` in [−1, 1] (y up) sampled bilinearly, clamped at the edges.
fn bilinear((n, texels): &(u32, Vec<Rgb>), x: f32, y: f32) -> Rgb {
    let n = *n as f32;
    let fx = ((x + 1.0) * 0.5 * n - 0.5).clamp(0.0, n - 1.0);
    let fy = ((1.0 - y) * 0.5 * n - 0.5).clamp(0.0, n - 1.0);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(n as usize - 1), (y0 + 1).min(n as usize - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let w = n as usize;
    let at = |x: usize, y: usize| texels[y * w + x];
    let lerp = |a: Rgb, b: Rgb, t: f32| [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
    lerp(lerp(at(x0, y0), at(x1, y0), tx), lerp(at(x0, y1), at(x1, y1), tx), ty)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt().max(1e-12);
    v.map(|c| c / l)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn luminance(c: Rgb) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The direction through texel `(u, v)` (each in [0, 1]) of D3D cube face `face` (+X, −X, +Y, −Y, +Z, −Z).
pub fn cube_direction(face: usize, u: f32, v: f32) -> [f32; 3] {
    let (s, t) = (u * 2.0 - 1.0, v * 2.0 - 1.0);
    normalize(match face {
        0 => [1.0, -t, -s],
        1 => [-1.0, -t, s],
        2 => [s, 1.0, t],
        3 => [s, -1.0, -t],
        4 => [s, -t, 1.0],
        _ => [-s, -t, -1.0],
    })
}

/// The probe baked from `sky`, drawn at `exposure`, in the layout of `config` with as many reflection mips as `like`.
pub fn bake_probe(sky: &SkyCapture, exposure: f32, config: &LedProbeConfig, like: &LedProbeState, ispc: &dyn IspcCompressor) -> Result<LedProbeState> {
    // The average radiance, and irradiance (over π) from the sky above the horizon for the ground's bounce.
    let mut sum = [0f64; 3];
    let mut area = 0f64;
    let mut up = [0f64; 3];
    sky.for_each_texel(|d, c, dw| {
        for k in 0..3 {
            sum[k] += f64::from(c[k] * dw);
            up[k] += f64::from(c[k] * d[2].max(0.0) * dw) / std::f64::consts::PI;
        }
        area += f64::from(dw);
    });
    let average: Rgb = sum.map(|v| (v / area) as f32);
    let ground: Rgb = up.map(|v| v as f32 * GROUND_ALBEDO);
    let lum = luminance(average);
    if lum <= 0.0 || !lum.is_finite() {
        bail!("the sky drew nothing");
    }
    // Below the horizon the sky, or the ground it lights where that is brighter.
    let seen = |d: [f32; 3], c: Rgb| if d[2] < 0.0 { [0, 1, 2].map(|k| c[k].max(ground[k])) } else { c };

    // The ambient cube: ±X, ±Y, ±Z.
    let axes: [[f32; 3]; 6] = [[1., 0., 0.], [-1., 0., 0.], [0., 1., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]];
    let mut e = [[0f64; 3]; 6];
    sky.for_each_texel(|d, c, dw| {
        let c = seen(d, c);
        for (i, n) in axes.iter().enumerate() {
            let cos = dot(*n, d).max(0.0);
            for k in 0..3 {
                e[i][k] += f64::from(c[k] * cos * dw) / std::f64::consts::PI;
            }
        }
    });
    let cube: [Rgb; 6] = e.map(|v| [0, 1, 2].map(|k| v[k] as f32 / average[k].max(1e-12)));

    let (nx, ny, nz) = config.voxel_dimensions;
    let (nx, ny, nz) = (nx.max(1) as usize, ny.max(1) as usize, nz.max(1) as usize);
    let mut irradiance_arrays: [Vec<u8>; 3] = Default::default();
    let mut irradiance_textures: [Vec<u8>; 3] = Default::default();
    for axis in 0..3 {
        let (pos, neg) = (cube[axis * 2], cube[axis * 2 + 1]);
        // [2][z][y][x] half3.
        let voxels = nx * ny * nz;
        let mut array = Vec::with_capacity(2 * voxels * 6);
        for value in [pos, neg] {
            for _ in 0..voxels {
                for c in value {
                    array.extend_from_slice(&f16_bits(c).to_le_bytes());
                }
            }
        }
        irradiance_arrays[axis] = array;
        // N.x × N.y × 2N.z BC6H: slices [0, N.z) hold +, the rest −.
        let blocks = nx.div_ceil(4) * ny.div_ceil(4);
        let (bp, bn) = (solid_block(pos, ispc)?, solid_block(neg, ispc)?);
        let mut texture = Vec::with_capacity(2 * nz * blocks * 16);
        for slice in 0..2 * nz {
            let b = if slice < nz { &bp } else { &bn };
            for _ in 0..blocks {
                texture.extend_from_slice(b);
            }
        }
        irradiance_textures[axis] = texture;
    }

    // The reflection cube.
    let size = config.reflection_face_size.max(4) as usize;
    let mips = like.reflection_mips.len().max(1);
    let capture_texel = 4.0 * std::f32::consts::PI / (6.0 * (CAPTURE_SIZE * CAPTURE_SIZE) as f32);
    let mut reflection_mips = Vec::with_capacity(mips);
    for mip in 0..mips {
        let s = (size >> mip).max(1);
        let roughness = if mips > 1 { (mip as f32 / (mips - 1) as f32).powf(ROUGHNESS_CURVE) } else { 0.0 };
        let mut faces: [Vec<u8>; 6] = Default::default();
        for (face, out) in faces.iter_mut().enumerate() {
            let texels: Vec<Rgb> = (0..s * s)
                .into_par_iter()
                .map(|i| {
                    let d = cube_direction(face, ((i % s) as f32 + 0.5) / s as f32, ((i / s) as f32 + 0.5) / s as f32);
                    prefiltered(sky, d, roughness, s, capture_texel).map(|c| c / lum)
                })
                .collect();
            *out = encode_bc6h(&texels, s, ispc)?;
        }
        reflection_mips.push(faces);
    }

    Ok(LedProbeState {
        irradiance_arrays,
        irradiance_textures,
        exposure_arrays: like.exposure_arrays.clone(),
        exposure_dimensions: like.exposure_dimensions,
        reflection_mips,
        exposure: lum * exposure,
        average_cube_color: ap_render_data::assets::math::Vec3::new(average[0] / lum, average[1] / lum, average[2] / lum),
    })
}

/// The sky towards `n` through a GGX lobe of `roughness` (n = v = r), sampled from the capture's pyramid at the level
/// matching each sample's footprint.
fn prefiltered(sky: &SkyCapture, n: [f32; 3], roughness: f32, face_size: usize, capture_texel: f32) -> Rgb {
    if roughness <= 0.0 {
        // Mip 0: the sky itself at the texel's footprint.
        let texel = 4.0 * std::f32::consts::PI / (6.0 * (face_size * face_size) as f32);
        let lod = (0.5 * (texel / capture_texel).log2()).max(0.0);
        return sky.radiance(n, lod);
    }
    let a = roughness * roughness;
    let tangent = normalize(if n[2].abs() < 0.999 { cross([0.0, 0.0, 1.0], n) } else { cross([1.0, 0.0, 0.0], n) });
    let bitangent = cross(n, tangent);
    let mut sum = [0f32; 3];
    let mut weight = 0f32;
    for i in 0..LOBE_SAMPLES {
        // Hammersley point, GGX half vector.
        let (u, v) = ((i as f32 + 0.5) / LOBE_SAMPLES as f32, (i.reverse_bits() as f32) / 4_294_967_296.0);
        let phi = 2.0 * std::f32::consts::PI * v;
        let cos_t = ((1.0 - u) / (1.0 + (a * a - 1.0) * u)).sqrt();
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let h = normalize([0, 1, 2].map(|k| tangent[k] * sin_t * phi.cos() + bitangent[k] * sin_t * phi.sin() + n[k] * cos_t));
        let nh = dot(n, h);
        let l = [0, 1, 2].map(|k| 2.0 * nh * h[k] - n[k]);
        let nl = dot(n, l);
        if nl <= 0.0 {
            continue;
        }
        // The sample's solid angle (pdf of the GGX half vector, n = v) against a capture texel's.
        let d = (nh * nh * (a * a - 1.0) + 1.0).max(1e-6);
        let pdf = a * a / (std::f32::consts::PI * d * d) / 4.0;
        let omega = 1.0 / (LOBE_SAMPLES as f32 * pdf.max(1e-6));
        let lod = (0.5 * (omega / capture_texel).log2() + 1.0).max(0.0);
        let c = sky.radiance(l, lod);
        for k in 0..3 {
            sum[k] += c[k] * nl;
        }
        weight += nl;
    }
    sum.map(|c| c / weight.max(1e-6))
}

/// One BC6H block of a single colour.
fn solid_block(c: Rgb, ispc: &dyn IspcCompressor) -> Result<[u8; 16]> {
    let block = encode_bc6h(&[c; 16], 4, ispc)?;
    block.try_into().ok().context("one BC6H block")
}

/// `s × s` texels as BC6H (padded to whole blocks, edge texels repeated).
fn encode_bc6h(texels: &[Rgb], s: usize, ispc: &dyn IspcCompressor) -> Result<Vec<u8>> {
    let p = s.div_ceil(4) * 4;
    let mut src = Vec::with_capacity(p * p * 8);
    for y in 0..p {
        for x in 0..p {
            let c = texels[y.min(s - 1) * s + x.min(s - 1)];
            for v in [c[0], c[1], c[2], 1.0] {
                src.extend_from_slice(&f16_bits(v).to_le_bytes());
            }
        }
    }
    let mut dst = vec![0u8; (p / 4) * (p / 4) * 16];
    ispc.compress(IspcFormat::Bc6h, &src, p, p, 8, &mut dst).map_err(|e| anyhow::anyhow!("BC6H: {e}"))?;
    Ok(dst)
}

/// An f32 as IEEE half bits (round to nearest; overflow to the largest finite, negatives and NaN to 0: BC6H_UF16 is
/// unsigned).
fn f16_bits(v: f32) -> u16 {
    if v.is_nan() || v <= 0.0 {
        return 0;
    }
    if v >= 65504.0 {
        return 0x7BFF;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mant = bits & 0x7F_FFFF;
    if exp <= 0 {
        // Subnormal.
        if exp < -10 {
            return 0;
        }
        let m = (mant | 0x80_0000) >> (1 - exp);
        return ((m + 0x1000) >> 13) as u16;
    }
    let h = ((exp as u32) << 10) | (mant >> 13);
    // Round half up on the dropped bits.
    (h + ((mant >> 12) & 1)).min(0x7BFF) as u16
}

/// Bakes `light`'s sky on a device and renderer of its own (blocking).
pub fn bake_sky(env: Arc<crate::environment::Environment>, light: &crate::environment::Light) -> Result<LedProbeState> {
    use viewport::{GpuOptions, Renderer as _};
    // Without its sky there is nothing to bake (the frame would hold the clear colour).
    env.sky(light).map_err(anyhow::Error::msg)?;
    let gpu = Gpu::create(GpuOptions { allow_warp_fallback: true, ..GpuOptions::default() })?;
    let mut r = PreviewRenderer::new(env.clone());
    r.light = light.clone();
    // Lit provisionally: the sky draws the same either way, and this bake is the one being made.
    r.bake_skies = false;
    r.time_override = Some(Duration::ZERO);
    r.device_created(&gpu)?;
    let capture = SkyCapture::capture(&mut r, &gpu);
    r.device_destroyed();
    let capture = capture?;
    let lighting = env.lighting(light);
    let exposure = lighting.exposure().context("the SSI has no sun parameters")?;
    let ispc = env.data.ispc().map_err(|e| anyhow::anyhow!("{e}"))?;
    bake_probe(&capture, exposure, &lighting.probe_config, lighting.probe_state(), ispc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_round_trip_the_values_a_probe_holds() {
        assert_eq!(f16_bits(1.0), 0x3C00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(65504.0), 0x7BFF);
        assert_eq!(f16_bits(1e9), 0x7BFF);
        assert_eq!(f16_bits(-1.0), 0);
        assert_eq!(f16_bits(f32::NAN), 0);
        assert_eq!(f16_bits(2f32.powi(-24)), 1);
    }

    #[test]
    fn cube_texels_point_out_of_their_faces() {
        for face in 0..6 {
            let d = cube_direction(face, 0.5, 0.5);
            let axis = face / 2;
            let sign = if face % 2 == 0 { 1.0 } else { -1.0 };
            assert!((d[axis] - sign).abs() < 1e-6, "face {face}: {d:?}");
        }
        // +Z: u runs along +X, v down the face along −Y (D3D's convention).
        assert!(cube_direction(4, 1.0, 0.5)[0] > 0.0 && cube_direction(4, 0.5, 1.0)[1] < 0.0);
    }
}
