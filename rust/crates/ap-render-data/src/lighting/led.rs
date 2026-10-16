//! Reader for Treyarch LED ("lighting export data") files, version 29 (C# `LedFile`; lighting_data.md 1;
//! `LightingExportData.cpp`). All little-endian; `str` = u32 length + chars, `vec<T>` = u32 count + data. Only the
//! `volumes` lump is decoded; other lumps are kept raw.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::assets::{DataError, Result};
use crate::assets::math::{Vec2, Vec3, Vec4};

/// Sun shadow tree of one lighting state (LED `lightStates[s].sst`).
#[derive(Clone, Debug)]
pub struct LedSunShadowTree {
    pub world_to_sst_transform: Vec<f32>,
    /// Goes to cb9 `sun.sstLightingConstants.dimensionInTiles`.
    pub dimension_in_tiles: Vec2,
    /// LED values; not the runtime cb values (those come from the runtime SST object).
    pub inches_per_texel: f32,
    pub span_inches: f32,
    /// SSI sun yaw/pitch the tree was baked for.
    pub yaw: f32,
    pub pitch: f32,
    /// u32 mips; `mips[0]` is the t40 `gSunShadowTree` structured buffer (stride 4).
    pub mips: Vec<Vec<u32>>,
    pub tile_info: Vec<u8>,
    pub min_max_width: u32,
    pub min_max_height: u32,
    pub min_max_mins: Vec<u32>,
    pub min_max_maxs: Vec<u32>,
}

/// One lighting state of a volume (`lightStates[s]`).
#[derive(Clone, Debug)]
pub struct LedLightState {
    /// SSI asset name (`default_morning`, ...).
    pub ssi: String,
    pub sun_shadow_tree: LedSunShadowTree,
}

/// A probe's data for one lighting state.
#[derive(Clone, Debug)]
pub struct LedProbeState {
    /// Uncompressed half3 ambient-cube arrays (X/Y/Z), 2*N.x*N.y*N.z voxels each, layout [2][z][y][x].
    pub irradiance_arrays: [Vec<u8>; 3],
    /// BC6H_UF16 blocks of the three 3D textures (N.x x N.y x 2N.z), t46/t47/t48.
    pub irradiance_textures: [Vec<u8>; 3],
    /// half arrays, not used by the preview.
    pub exposure_arrays: [Vec<u8>; 3],
    pub exposure_dimensions: [u32; 3],
    /// Reflection cube: [mip][face] BC6H_UF16 blocks, face order +X,-X,+Y,-Y,+Z,-Z (t51).
    pub reflection_mips: Vec<[Vec<u8>; 6]>,
    /// Goes to cb9 `sun.globalProbeExposure`.
    pub exposure: f32,
    /// Goes to cb9 `sun.avgGlobalProbeColor`.
    pub average_cube_color: Vec3,
}

/// The 188-byte LED probe config (lighting_data.md 1.2).
#[derive(Clone, Debug)]
pub struct LedProbeConfig {
    pub raw: Vec<u8>,
    pub origin: Vec3,
    pub axes: [Vec3; 3],
    pub extents: Vec3,
    pub center: Vec3,
    pub radius: f32,
    pub reflection_face_size: u32,
    pub probe_blend_count: u8,
    /// Diffuse volume voxel dims N (textures are N.x x N.y x 2N.z).
    pub voxel_dimensions: (i32, i32, i32),
}

impl LedProbeConfig {
    /// Box +side relative to the origin: `extents + (centre - origin)`.
    pub fn extent_positive(&self) -> Vec3 {
        self.extents + (self.center - self.origin)
    }

    /// Box -side relative to the origin: `extents - (centre - origin)`.
    pub fn extent_negative(&self) -> Vec3 {
        self.extents - (self.center - self.origin)
    }

    fn parse(b: Vec<u8>) -> LedProbeConfig {
        let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let v = |o: usize| Vec3::new(f(o), f(o + 4), f(o + 8));
        LedProbeConfig {
            origin: v(0),
            axes: [v(12), v(24), v(36)],
            extents: v(48),
            center: v(60),
            radius: f(72),
            reflection_face_size: u32::from_le_bytes([b[76], b[77], b[78], b[79]]),
            probe_blend_count: b[82],
            voxel_dimensions: (i32::from(b[83]), i32::from(b[84]), i32::from(b[85])),
            raw: b,
        }
    }
}

/// A probe of a volume.
#[derive(Clone, Debug)]
pub struct LedProbe {
    pub config: Arc<LedProbeConfig>,
    /// Per lighting state (`None` where the state mask bit is clear). Shared: the preview lighting states point at these.
    pub states: [Option<Arc<LedProbeState>>; 4],
}

/// A lighting volume (the `volumes` lump holds one for assetviewer.led).
#[derive(Clone, Debug)]
pub struct LedVolume {
    pub light_export_flags: u32,
    pub light_state_mask: u32,
    pub shadow_split_distance: f32,
    pub shadow_bias_scale: f32,
    pub transition_time: f32,
    pub stream_lighting: bool,
    pub world_clip_planes: Vec<Vec4>,
    /// Per lighting state 0..3 (`None` where the mask bit is clear).
    pub light_states: [Option<Arc<LedLightState>>; 4],
    pub light_state_info: Vec<(String, u32)>,
    pub probes: Vec<LedProbe>,
    pub probe_blend_count: i32,
    pub world_vista_clip_planes: Vec<Vec4>,
}

/// One lump: its version and raw bytes.
#[derive(Clone, Debug)]
pub struct LedLump {
    pub version: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct LedFile {
    pub version: u32,
    pub sub_version: u32,
    pub export_info: String,
    /// All lumps by name.
    pub lumps: HashMap<String, LedLump>,
    pub volumes: Vec<LedVolume>,
}

impl LedFile {
    /// Reads and parses an LED file.
    pub fn load(path: &Path) -> Result<LedFile> {
        let data = std::fs::read(path).map_err(|e| DataError::io(path, e))?;
        Self::parse(&data, &path.to_string_lossy())
    }

    /// Parses an LED image; `label` names it in errors.
    pub fn parse(d: &[u8], label: &str) -> Result<LedFile> {
        if d.len() < 12 || &d[..4] != b"LED\0" {
            return Err(DataError::Invalid(format!("{label}: not an LED file.")));
        }
        let mut r = Reader::new(d, label);
        r.pos = 4;
        let version = r.u32()?;
        if version != 29 {
            return Err(DataError::Invalid(format!("{label}: LED version {version}, expected 29.")));
        }
        let sub_version = r.u32()?;
        let export_info = r.str()?;
        let lump_count = r.u32()?;
        let mut lumps = HashMap::new();
        for _ in 0..lump_count {
            let name = r.str()?;
            let version = r.u32()?;
            lumps.insert(name, LedLump { version, data: r.vec(1)? });
        }
        let volumes = match lumps.get("volumes") {
            Some(v) => read_volumes(&v.data, v.version, label)?,
            None => Vec::new(),
        };
        Ok(LedFile { version, sub_version, export_info, lumps, volumes })
    }
}

fn read_volumes(data: &[u8], lump_version: u32, label: &str) -> Result<Vec<LedVolume>> {
    let label = format!("{label}:volumes");
    let mut r = Reader::new(data, &label);
    let mut list = Vec::new();
    let count = r.u32()?;
    for _ in 0..count {
        let flags = r.u32()?;
        let mask = r.u32()?;
        let split = r.f32()?;
        let bias = r.f32()?;
        let transition = r.f32()?;
        let stream = r.u8()? != 0;
        let clip = r.vec4_list()?;

        let mut states: [Option<Arc<LedLightState>>; 4] = [None, None, None, None];
        for (s, slot) in states.iter_mut().enumerate() {
            if (mask >> s) & 1 != 0 {
                *slot = Some(Arc::new(read_light_state(&mut r)?));
            }
        }

        let info_count = r.u32()?;
        let mut infos = Vec::new();
        for _ in 0..info_count {
            let ssi = r.str()?;
            let bake = r.u32()?;
            if lump_version >= 2 {
                r.pos = r.pos.saturating_add(16); // lens flare uuid
            }
            infos.push((ssi, bake));
        }

        let probe_count = r.u32()?;
        let mut probes = Vec::new();
        for _ in 0..probe_count {
            let config = Arc::new(LedProbeConfig::parse(r.bytes(188)?));
            let mut pstates: [Option<Arc<LedProbeState>>; 4] = [None, None, None, None];
            for (s, slot) in pstates.iter_mut().enumerate() {
                if (mask >> s) & 1 != 0 {
                    *slot = Some(Arc::new(read_probe_state(&mut r, &label)?));
                }
            }
            probes.push(LedProbe { config, states: pstates });
        }

        // Fixed from 0.4.4: the count was read as a signed int, so a count with the high bit set moved the cursor
        // backwards and the lump parsed garbage (or looped) instead of failing.
        let blend_raw = r.u32()?;
        let blend_count = i32::try_from(blend_raw)
            .map_err(|_| DataError::Invalid(format!("{label}: probe blend count {blend_raw} is not a valid count.")))?;
        r.pos = r.pos.saturating_add(blend_count as usize * 584);
        let vista = r.vec4_list()?;
        if lump_version > 2 {
            let ext = r.u32()?;
            for _ in 0..ext {
                r.vec4_list()?;
            }
        }

        list.push(LedVolume {
            light_export_flags: flags,
            light_state_mask: mask,
            shadow_split_distance: split,
            shadow_bias_scale: bias,
            transition_time: transition,
            stream_lighting: stream,
            world_clip_planes: clip,
            light_states: states,
            light_state_info: infos,
            probes,
            probe_blend_count: blend_count,
            world_vista_clip_planes: vista,
        });
    }
    if r.pos != data.len() {
        return Err(DataError::Invalid(format!("{label}: volumes lump parsed {} of {} bytes.", r.pos, data.len())));
    }
    Ok(list)
}

/// One `lightStates[s]`: the SSI name and its sun shadow tree.
fn read_light_state(r: &mut Reader<'_>) -> Result<LedLightState> {
    let ssi = r.str()?;
    let xf = r.floats(16)?;
    let dim = Vec2::new(r.f32()?, r.f32()?);
    let (ipt, span, yaw, pitch) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
    let mip_count = r.u32()?;
    let mut mips = Vec::new();
    for _ in 0..mip_count {
        mips.push(r.u32_vec()?);
    }
    let tile = r.vec(1)?;
    let (w, h) = (r.u32()?, r.u32()?);
    let mins = r.u32_vec()?;
    let maxs = r.u32_vec()?;
    Ok(LedLightState {
        ssi,
        sun_shadow_tree: LedSunShadowTree {
            world_to_sst_transform: xf,
            dimension_in_tiles: dim,
            inches_per_texel: ipt,
            span_inches: span,
            yaw,
            pitch,
            mips,
            tile_info: tile,
            min_max_width: w,
            min_max_height: h,
            min_max_mins: mins,
            min_max_maxs: maxs,
        },
    })
}

/// A probe's data for one lighting state.
fn read_probe_state(r: &mut Reader<'_>, label: &str) -> Result<LedProbeState> {
    let irr_arrays = [r.vec(6)?, r.vec(6)?, r.vec(6)?];
    let irr_tex = [r.vec(1)?, r.vec(1)?, r.vec(1)?];
    let exp_arrays = [r.vec(2)?, r.vec(2)?, r.vec(2)?];
    let exp_dim = [r.u32()?, r.u32()?, r.u32()?];
    let mip_count = r.u32()?;
    let n = r.u32()?;
    if n != mip_count {
        return Err(DataError::Invalid(format!("{label}: reflection mip count mismatch ({n} vs {mip_count}).")));
    }
    let mut refl = Vec::new();
    for _ in 0..mip_count {
        refl.push([r.vec(1)?, r.vec(1)?, r.vec(1)?, r.vec(1)?, r.vec(1)?, r.vec(1)?]);
    }
    let exposure = r.f32()?;
    let avg = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
    Ok(LedProbeState {
        irradiance_arrays: irr_arrays,
        irradiance_textures: irr_tex,
        exposure_arrays: exp_arrays,
        exposure_dimensions: exp_dim,
        reflection_mips: refl,
        exposure,
        average_cube_color: avg,
    })
}

struct Reader<'a> {
    data: &'a [u8],
    label: &'a str,
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], label: &'a str) -> Self {
        Reader { data, label, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos > self.data.len() || n > self.data.len() - self.pos {
            return Err(DataError::Invalid(format!("{}: read of {} bytes at 0x{:x} runs past the end.", self.label, n, self.pos)));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32> {
        self.u32().map(f32::from_bits)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        self.take(n).map(<[u8]>::to_vec)
    }

    /// A length-prefixed Latin-1 string.
    fn str(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.iter().map(|&b| b as char).collect())
    }

    /// A `vec<T>` of `element_size`-byte elements, as raw bytes.
    fn vec(&mut self, element_size: usize) -> Result<Vec<u8>> {
        let n = self.u32()? as usize;
        let bytes = n.checked_mul(element_size).ok_or_else(|| DataError::Invalid(format!("{}: vector length {n} overflows.", self.label)))?;
        self.bytes(bytes)
    }

    fn u32_vec(&mut self) -> Result<Vec<u32>> {
        let b = self.vec(4)?;
        Ok(b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }

    fn floats(&mut self, n: usize) -> Result<Vec<f32>> {
        (0..n).map(|_| self.f32()).collect()
    }

    fn vec4_list(&mut self) -> Result<Vec<Vec4>> {
        let n = self.u32()? as usize;
        let mut l = Vec::with_capacity(n.min(self.data.len() / 16 + 1));
        for _ in 0..n {
            l.push(Vec4::new(self.f32()?, self.f32()?, self.f32()?, self.f32()?));
        }
        Ok(l)
    }
}
