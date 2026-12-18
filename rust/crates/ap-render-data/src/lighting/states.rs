//! The four preview lighting presets APE builds from `share\raw\maps\mp\assetviewer.led` (volume 0, probe 0) plus the SSI
//! assets in `source_data\ssi.gdt` (C# `LightingStates`, `SunParameters`; lighting_data.md 5).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::parse::fold_key;

use super::led::{LedFile, LedLightState, LedProbeConfig, LedProbeState, LedSunShadowTree};
use crate::assets::builtin_images::BuiltinImages;
use crate::assets::dxgi;
use crate::assets::{DataError, PayloadReader, Result};
use crate::assets::gdt::{GdtEntry, GdtLookup, parse_f32, parse_gdt};
use crate::assets::image_cache::{CachedImage, ImageCache, ImageClass};
use crate::assets::math::{Vec2, Vec3};

/// APE's preview lighting presets (`HKCU\Software\Treyarch\APE\Preview\LightState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewLightState {
    Morning = 0,
    Day = 1,
    Sunset = 2,
    Night = 3,
}

impl PreviewLightState {
    pub const ALL: [PreviewLightState; 4] =
        [PreviewLightState::Morning, PreviewLightState::Day, PreviewLightState::Sunset, PreviewLightState::Night];
}

/// `srgb_to_linear` (elementwise): `c = clamp(c, 0, 1); c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)`. The
/// HLSL expression evaluator of the techset code has the same function.
pub fn srgb_to_linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Sun and exposure parameters of an SSI asset (`Gfx_LoadSSI` 0x140270AA0; pipeline.md 3.1-3.3).
#[derive(Clone, Debug)]
pub struct SunParameters {
    pub name: String,
    pub pitch: f32,
    pub yaw: f32,
    /// GDT `colorSRGB` rgb.
    pub color_srgb: Vec3,
    pub stops: f32,
    pub spec_compensation: f32,
    pub penumbra_inches: f32,
    pub skybox_model: String,
    pub enable_sun: bool,
    pub dynamic_shadow: bool,
    pub ev_compensation: f32,
    pub ev_min: f32,
    pub ev_max: f32,
    pub bounce_count: i32,
}

impl SunParameters {
    /// `2^stops`, goes to cb9 `sun.intensity`.
    pub fn intensity(&self) -> f32 {
        2f32.powf(self.stops)
    }

    /// `srgb_to_linear(colorSRGB)`.
    pub fn linear_color(&self) -> Vec3 {
        Vec3::new(
            srgb_to_linear(f64::from(self.color_srgb.x)) as f32,
            srgb_to_linear(f64::from(self.color_srgb.y)) as f32,
            srgb_to_linear(f64::from(self.color_srgb.z)) as f32,
        )
    }

    /// `linear(colorSRGB) * 2^stops`, goes to cb9 `sun.color`.
    pub fn color(&self) -> Vec3 {
        self.linear_color() * self.intensity()
    }

    /// `clamp(2^spec_comp, 0, 65504)`, goes to cb9 `sun.specScale`.
    pub fn spec_scale(&self) -> f32 {
        2f32.powf(self.spec_compensation).clamp(0.0, 65504.0)
    }

    /// Direction to the sun: `(-cosP*cosY, -cosP*sinY, sinP)`, goes to cb9 `sun.wldDir`.
    pub fn world_direction(&self) -> Vec3 {
        Self::world_direction_for(self.pitch, self.yaw)
    }

    /// Sun direction for an arbitrary (user-rotated) pitch/yaw in degrees.
    pub fn world_direction_for(pitch_degrees: f32, yaw_degrees: f32) -> Vec3 {
        let p = f64::from(pitch_degrees) * std::f64::consts::PI / 180.0;
        let y = f64::from(yaw_degrees) * std::f64::consts::PI / 180.0;
        Vec3::new((-p.cos() * y.cos()) as f32, (-p.cos() * y.sin()) as f32, p.sin() as f32)
    }

    /// cb9 `skyRotation` = (sin yaw, cos yaw).
    pub fn sky_rotation(&self) -> Vec2 {
        let y = f64::from(self.yaw) * std::f64::consts::PI / 180.0;
        Vec2::new(y.sin() as f32, y.cos() as f32)
    }

    /// Preview exposure (pipeline.md 3.3): `2^(clamp(log2(P) + 5, evmin, evmax) - 3)` with P = the global probe exposure.
    pub fn exposure_for(&self, global_probe_exposure: f32) -> f32 {
        let ev = f64::from(global_probe_exposure).log2() + 5.0;
        // Fixed from 0.4.4: `Math.Clamp` threw on an SSI whose evmin is above its evmax; the range is applied as
        // max(ev, evmin) then min(.., evmax) instead, so evmax wins.
        let ev = ev.max(f64::from(self.ev_min)).min(f64::from(self.ev_max));
        2f64.powf(ev - 3.0) as f32
    }

    /// Reads the SSI fields of a GDT entry (`ssi.gdf`).
    pub fn from_gdt(name: &str, f: &HashMap<String, String>) -> SunParameters {
        let num = |k: &str, d: f32| f.get(k).and_then(|s| parse_f32(s)).unwrap_or(d);
        let rgb: Vec<f32> = f
            .get("colorSRGB")
            .map_or("1 1 1 1", String::as_str)
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(|x| parse_f32(x).unwrap_or(0.0))
            .collect();
        let at = |i: usize| rgb.get(i).copied().unwrap_or(0.0);
        SunParameters {
            name: name.to_string(),
            pitch: num("pitch", 0.0),
            yaw: num("yaw", 0.0),
            color_srgb: Vec3::new(at(0), at(1), at(2)),
            stops: num("stops", 0.0),
            spec_compensation: num("spec_comp", 0.0),
            penumbra_inches: num("penumbra_inches", 0.0),
            skybox_model: f.get("skyboxmodel").cloned().unwrap_or_default(),
            enable_sun: num("enablesun", 0.0) != 0.0,
            dynamic_shadow: num("dynamicShadow", 0.0) != 0.0,
            ev_compensation: num("evcmp", 0.0),
            ev_min: num("evmin", 0.0),
            ev_max: num("evmax", 0.0),
            bounce_count: (num("bounceCount", 1.0) as i32).clamp(1, 10),
        }
    }
}

/// A BC6H 3D texture of a diffuse probe volume (t46/t47/t48).
#[derive(Clone, Copy, Debug)]
pub struct ProbeVolumeTexture<'a> {
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    pub data: &'a [u8],
}

impl ProbeVolumeTexture<'_> {
    pub const DXGI_FORMAT: u32 = dxgi::BC6H_UF16;

    /// Bytes per row of 4x4 blocks.
    pub fn row_pitch(&self) -> i32 {
        (self.width / 4).max(1) * 16
    }

    /// Bytes per depth slice.
    pub fn slice_pitch(&self) -> i32 {
        self.row_pitch() * (self.height / 4).max(1)
    }
}

/// The BC6H reflection cube (t51, bound as a 1-cube TextureCubeArray).
#[derive(Clone, Copy, Debug)]
pub struct ReflectionCube<'a> {
    pub face_size: i32,
    /// `[mip][face]` BC6H blocks; subresource index = `mip + face * mip_count`.
    pub mips: &'a [[Vec<u8>; 6]],
}

impl ReflectionCube<'_> {
    pub const DXGI_FORMAT: u32 = dxgi::BC6H_UF16;

    pub fn mip_count(&self) -> usize {
        self.mips.len()
    }

    pub fn row_pitch(&self, mip: u32) -> i32 {
        ((self.face_size >> mip) / 4).max(1) * 16
    }
}

/// Everything one preview lighting preset needs, ready for upload. The big arrays are shared with the `LedFile` they
/// came from.
#[derive(Clone, Debug)]
pub struct PreviewLighting {
    pub state: PreviewLightState,
    /// SSI asset name from the LED (`default_morning`, ...).
    pub ssi_name: String,
    /// Sun parameters from the SSI GDT asset (`None` when the asset was not found).
    pub sun: Option<SunParameters>,
    pub sun_shadow_tree_source: Arc<LedLightState>,
    pub probe_config: Arc<LedProbeConfig>,
    probe_state: Arc<LedProbeState>,
}

impl PreviewLighting {
    /// This preset lit by another SSI: its sun and sky, with `probe` (a bake of that sky) or, until there is one, this
    /// preset's probe.
    pub fn with_ssi(&self, ssi_name: &str, sun: Option<SunParameters>, probe: Option<Arc<LedProbeState>>) -> PreviewLighting {
        PreviewLighting { ssi_name: ssi_name.to_owned(), sun, probe_state: probe.unwrap_or_else(|| Arc::clone(&self.probe_state)), ..self.clone() }
    }

    /// The probe's data (the LED's, or a bake's).
    pub fn probe_state(&self) -> &LedProbeState {
        &self.probe_state
    }

    /// t40 `gSunShadowTree` (`StructuredBuffer<uint>`).
    pub fn sun_shadow_tree(&self) -> &[u32] {
        self.sun_shadow_tree_source.sun_shadow_tree.mips.first().map_or(&[], Vec::as_slice)
    }

    pub fn sun_shadow_tree_source_tree(&self) -> &LedSunShadowTree {
        &self.sun_shadow_tree_source.sun_shadow_tree
    }

    /// cb9 `sun.sstLightingConstants.dimensionInTiles`.
    pub fn sun_shadow_tree_dimension_in_tiles(&self) -> Vec2 {
        self.sun_shadow_tree_source.sun_shadow_tree.dimension_in_tiles
    }

    /// t46/t47/t48: X, Y, Z ambient-cube volumes.
    pub fn probe_volumes(&self) -> [ProbeVolumeTexture<'_>; 3] {
        let (nx, ny, nz) = self.probe_config.voxel_dimensions;
        let t = &self.probe_state.irradiance_textures;
        [0, 1, 2].map(|i| ProbeVolumeTexture { width: nx, height: ny, depth: 2 * nz, data: &t[i] })
    }

    /// t51 reflection cube.
    pub fn reflection(&self) -> ReflectionCube<'_> {
        ReflectionCube { face_size: self.probe_config.reflection_face_size as i32, mips: &self.probe_state.reflection_mips }
    }

    /// cb9 `sun.globalProbeExposure`.
    pub fn global_probe_exposure(&self) -> f32 {
        self.probe_state.exposure
    }

    /// cb9 `sun.avgGlobalProbeColor`.
    pub fn average_global_probe_color(&self) -> Vec3 {
        self.probe_state.average_cube_color
    }

    /// cb9 `exposure` (= `exposureClamped`); `None` without SSI data.
    pub fn exposure(&self) -> Option<f32> {
        self.sun.as_ref().map(|s| s.exposure_for(self.global_probe_exposure()))
    }

    /// cb9 `globalProbe.data` (float[12] @992; lighting_data.md 2.4): box centre - camera, `1/(extentPos+extentNeg)`,
    /// `(N-1)/T`, `0.5/T` with T = (N.x, N.y, 2N.z).
    pub fn global_probe_data(&self, camera_world_position: Vec3) -> [f32; 12] {
        let c = &self.probe_config;
        let (nx, ny, nz) = c.voxel_dimensions;
        let n = Vec3::new(nx as f32, ny as f32, nz as f32);
        let t = Vec3::new(nx as f32, ny as f32, (2 * nz) as f32);
        let rel = c.center - camera_world_position;
        let inv = Vec3::ONE / (c.extent_positive() + c.extent_negative());
        let scale = (n - Vec3::ONE) / t;
        let bias = Vec3::splat(0.5) / t;
        [rel.x, rel.y, rel.z, inv.x, inv.y, inv.z, scale.x, scale.y, scale.z, bias.x, bias.y, bias.z]
    }
}

/// The four preview lighting presets.
#[derive(Debug)]
pub struct LightingStates {
    pub led: LedFile,
    pub states: Vec<PreviewLighting>,
}

impl LightingStates {
    /// The preset for `state`.
    pub fn get(&self, state: PreviewLightState) -> Option<&PreviewLighting> {
        self.states.iter().find(|s| s.state == state)
    }

    /// Path of the LED APE reads.
    pub fn led_path(install_root: &Path) -> PathBuf {
        install_root.join("share").join("raw").join("maps").join("mp").join("assetviewer.led")
    }

    /// Path of the SSI assets (`source_data\ssi.gdt`).
    pub fn ssi_gdt_path(install_root: &Path) -> PathBuf {
        install_root.join("source_data").join("ssi.gdt")
    }

    /// Loads the LED and resolves each state's SSI from `ssi.gdt` (when given), then `gdt`.
    pub fn load(led_path: &Path, ssi_gdt_path: Option<&Path>, gdt: Option<&dyn GdtLookup>) -> Result<LightingStates> {
        let led = LedFile::load(led_path)?;
        let ssi_entries = match ssi_gdt_path.filter(|p| p.is_file()) {
            Some(p) => {
                let bytes = std::fs::read(p).map_err(|e| DataError::io(p, e))?;
                Some(ssi_entries(&bytes, &p.to_string_lossy()))
            }
            None => None,
        };
        Self::from_led(led, ssi_entries.as_ref(), gdt)
    }

    /// As `load` for an LED already read and SSI entries already indexed by `ssi_entries`.
    pub fn from_led(led: LedFile, ssi: Option<&HashMap<String, GdtEntry>>, gdt: Option<&dyn GdtLookup>) -> Result<LightingStates> {
        let Some((volume, probe)) = led.volumes.first().and_then(|v| v.probes.first().map(|p| (v, p))) else {
            return Err(DataError::Invalid("assetviewer.led has no volume/probe.".into()));
        };
        let mut states = Vec::new();
        for s in 0..4 {
            let (Some(ls), Some(ps)) = (&volume.light_states[s], &probe.states[s]) else { continue };
            let entry = ssi
                .and_then(|m| m.get(fold_key(&ls.ssi).as_ref()).cloned())
                .or_else(|| gdt.and_then(|g| g.find_typed(&ls.ssi, "ssi")));
            states.push(PreviewLighting {
                state: PreviewLightState::ALL[s],
                ssi_name: ls.ssi.clone(),
                sun: entry.map(|e| SunParameters::from_gdt(&ls.ssi, &e.fields)),
                sun_shadow_tree_source: Arc::clone(ls),
                probe_config: Arc::clone(&probe.config),
                probe_state: Arc::clone(ps),
            });
        }
        Ok(LightingStates { led, states })
    }

    /// t44 `gEnvBRDFGeneric`: the cached `$env_brdf_generic` image (`Texture_dualscalar_uncomp_mipNone\env_brdf_generic.tif_0_*.lz4`,
    /// R8G8_UNORM 64x64).
    pub fn load_env_brdf(cache: &ImageCache, reader: &dyn PayloadReader) -> Result<Option<CachedImage>> {
        BuiltinImages::load(cache, "$env_brdf_generic", Some(ImageClass::DualScalar), reader)
    }
}

/// The entries of `ssi.gdt` by name, ignoring case, the last of a name winning.
pub fn ssi_entries(gdt_bytes: &[u8], source: &str) -> HashMap<String, GdtEntry> {
    let text = GdtEncoding::western().decode(gdt_bytes);
    let mut map = HashMap::new();
    for e in parse_gdt(&text, source) {
        map.insert(fold_key(&e.name).into_owned(), e);
    }
    map
}
