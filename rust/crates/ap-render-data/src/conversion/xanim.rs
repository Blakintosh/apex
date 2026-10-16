//! xanim_bin + the target model's skeleton → the payload APE caches under `ToolsGfx\xanims\v11` (C# `XAnimSource`,
//! `XModelSkeleton`, `XAnimConverter`; APE `XAnim_Convert` 0x140635590, conversion.md §3; AP-DATA-52, AP-DATA-70..72).
//!
//! Pure: reads the two source files, writes nothing, safe to call from any thread. The payload is `f32 fps`,
//! `u32 frames`, `u32 n` delta samples (quat × n, vec3 × n), `u32 bones` × {`char[128]`, `u32 samples`, quats,
//! vec3s, 16 B extras}, `u32 notes` × {`u32 frame`, `char[128]`}.

// The arithmetic is written as APE's code evaluates it (operand order, `x * -1.0`, `!(a > b)` for NaN), so these
// lints' rewrites stay out.
#![allow(clippy::assign_op_pattern, clippy::neg_multiply, clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::conversion::bin_tokens::{Kind, TokenStream, read_bin_file};
use crate::hashing::{CacheHash, Signatures, xanim_hash};
use crate::io::{DataError, DataResult};

type Mat3 = [f32; 9];

/// One part's transform in one frame (76 bytes in APE): offset, scale, 3x3 rotation rows X, Y, Z (row vectors) and
/// the optional `EXTRA` channel, written verbatim into the cache.
#[derive(Debug, Clone, Copy, Default)]
pub struct PartFrame {
    pub offset: [f32; 3],
    pub scale: [f32; 3],
    pub m: Mat3,
    pub extra: [f32; 4],
}

/// A parsed xanim_bin (APE `XAnim_ParseBin` 0x1406500B0). Part names are lower-cased ASCII-only (C `strlwr`).
#[derive(Debug, Clone, Default)]
pub struct XAnimSource {
    pub framerate: u16,
    /// Lower-cased part names, Latin-1 bytes (index = part number).
    pub part_names: Vec<Vec<u8>>,
    /// FRAME numbers as authored (notetrack frames are made relative to the first).
    pub frame_numbers: Vec<u32>,
    /// `frames[f][part]`.
    pub frames: Vec<Vec<PartFrame>>,
    /// The first notetrack's keys: (frame, name of at most 127 bytes).
    pub notes: Vec<(u32, Vec<u8>)>,
}

/// One bone of an xmodel_bin in bind pose (model space), as APE's loader stores it.
#[derive(Debug, Clone, Default)]
pub struct SkeletonBone {
    /// Lower-cased (ASCII only), at most 127 bytes.
    pub name: Vec<u8>,
    pub parent: i32,
    pub offset: [f32; 3],
    pub scale: [f32; 3],
    pub m: Mat3,
}

fn strlwr(s: &[u8]) -> Vec<u8> {
    s.iter().map(|b| b.to_ascii_lowercase()).collect()
}

fn read_transform(ts: &mut TokenStream<'_>) -> DataResult<([f32; 3], [f32; 3], Mat3)> {
    let o = ts.expect("OFFSET", Some(Kind::Vector3))?.f;
    let s = if ts.next_is("SCALE", Some(Kind::Vector3))? {
        let s = ts.expect("SCALE", Some(Kind::Vector3))?.f;
        [s[0], s[1], s[2]]
    } else {
        [1.0; 3]
    };
    let x = ts.expect("X", Some(Kind::Vector316Bit))?.f;
    let y = ts.expect("Y", Some(Kind::Vector316Bit))?.f;
    let z = ts.expect("Z", Some(Kind::Vector316Bit))?.f;
    Ok(([o[0], o[1], o[2]], s, [x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2]]))
}

impl XAnimSource {
    pub fn load(xanim_bin: &Path) -> DataResult<Self> {
        Self::parse(&read_bin_file(xanim_bin)?, &xanim_bin.display().to_string())
    }

    /// Parses a decompressed xanim_bin.
    pub fn parse(data: &[u8], label: &str) -> DataResult<Self> {
        let mut ts = TokenStream::new(data, label);
        ts.expect("ANIMATION", Some(Kind::Section))?;
        let version = ts.expect("VERSION", Some(Kind::UShort))?.i0;
        if version > 4 {
            return Err(ts.error(format_args!("expecting version 4 but found version {version}")));
        }
        let num_parts = ts.expect("NUMPARTS", Some(Kind::UShort))?.i0;
        let mut a = XAnimSource::default();
        for i in 0..num_parts {
            let t = ts.expect("PART", Some(Kind::UShortString))?;
            if t.i0 != i {
                return Err(ts.error(format_args!("part number {} out of sync", t.i0)));
            }
            a.part_names.push(strlwr(&t.s));
        }
        a.framerate = ts.expect("FRAMERATE", Some(Kind::UShort))?.i0 as u16;
        let num_frames = ts.expect("NUMFRAMES", Some(Kind::UInt))?.i0 as u32;
        if num_frames == 0 {
            return Err(ts.error("NUMFRAMES must be non-zero"));
        }
        for _ in 0..num_frames {
            a.frame_numbers.push(ts.expect("FRAME", Some(Kind::UInt))?.i0 as u32);
            let mut parts = Vec::with_capacity(num_parts as usize);
            for p in 0..num_parts {
                if ts.expect("PART", Some(Kind::UShort))?.i0 != p {
                    return Err(ts.error("part number out of sync"));
                }
                let (offset, scale, m) = read_transform(&mut ts)?;
                let mut pf = PartFrame { offset, scale, m, extra: [0.0; 4] };
                if ts.next_is("EXTRA", Some(Kind::Vector4))? {
                    pf.extra = ts.expect("EXTRA", Some(Kind::Vector4))?.f;
                }
                parts.push(pf);
            }
            a.frames.push(parts);
        }
        // XAnim_ParseNotetracks 0x14064FFC0: NOTETRACKS, then skip to the first NUMKEYS; only that track is read.
        let mut have_keys = ts.next_is("NUMKEYS", Some(Kind::UShort))?;
        if !have_keys && ts.next_is("NOTETRACKS", Some(Kind::Section))? {
            have_keys = ts.skip_to("NUMKEYS", Kind::UShort)?;
        }
        if have_keys {
            let num_keys = ts.expect("NUMKEYS", Some(Kind::UShort))?.i0;
            for _ in 0..num_keys {
                let t = ts.expect("FRAME", Some(Kind::FrameNote))?;
                let mut name = t.s;
                name.truncate(127);
                a.notes.push((t.i0 as u32, name));
            }
        }
        Ok(a)
    }
}

/// The bone section of an xmodel_bin, loaded bones-only for xanim conversion (APE `XModel_ParseBones` 0x14064E1B0 +
/// `XModel_ParseBoneXforms` 0x14064E340).
pub fn load_skeleton(xmodel_bin: &Path) -> DataResult<Vec<SkeletonBone>> {
    parse_skeleton(&read_bin_file(xmodel_bin)?, &xmodel_bin.display().to_string())
}

/// [`load_skeleton`] over a decompressed xmodel_bin.
pub fn parse_skeleton(data: &[u8], label: &str) -> DataResult<Vec<SkeletonBone>> {
    let mut ts = TokenStream::new(data, label);
    ts.expect("MODEL", Some(Kind::Section))?;
    let version = ts.expect("VERSION", Some(Kind::UShort))?.i0;
    if version > 7 {
        return Err(ts.error(format_args!("expecting version 7 but found version {version}")));
    }
    let n = ts.expect("NUMBONES", Some(Kind::UShort))?.i0;
    if n > 0x2000 {
        return Err(ts.error("too many bones in model"));
    }
    if ts.next_is("NUMCOSMETICBONES", Some(Kind::Int))? {
        ts.next()?;
    }
    let mut bones = Vec::with_capacity(n as usize);
    for i in 0..n {
        let t = ts.expect("BONE", Some(Kind::BoneInfo))?;
        if t.i0 != i {
            return Err(ts.error(format_args!("bone number {} out of sync", t.i0)));
        }
        if t.i1 < -1 || t.i1 >= n {
            return Err(ts.error(format_args!("parent bone out of range for bone {}", t.i0)));
        }
        let mut name = t.s;
        name.truncate(127);
        bones.push(SkeletonBone { name: strlwr(&name), parent: t.i1, ..SkeletonBone::default() });
    }
    for (i, b) in bones.iter_mut().enumerate() {
        if ts.expect("BONE", Some(Kind::UShort))?.i0 != i as i32 {
            return Err(ts.error("bone number out of sync"));
        }
        (b.offset, b.scale, b.m) = read_transform(&mut ts)?;
    }
    Ok(bones)
}

/// The GDT xanim fields that drive conversion and the anim half of the cache key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XAnimSettings {
    /// GDT `type`, matched case-sensitively: absolute, relative, delta, delta3d, additive, mp_torso, mp_legs,
    /// mp_fullbody.
    pub kind: String,
    /// GDT `looping` != 0.
    pub looping: bool,
    /// GDT `useBones` != 0.
    pub use_bones: bool,
    /// GDT `node` (usually empty).
    pub node: String,
}

impl XAnimSettings {
    /// From a GDT xanim entry's fields (keys exact; missing → "" and false; a flag is an integer ≠ 0).
    pub fn from_gdt<K: AsRef<str>, V: AsRef<str>>(fields: &[(K, V)]) -> Self {
        let get = |k: &str| fields.iter().find(|(key, _)| key.as_ref() == k).map(|(_, v)| v.as_ref());
        let flag = |k: &str| get(k).and_then(|v| v.trim().parse::<i32>().ok()).is_some_and(|i| i != 0);
        XAnimSettings {
            kind: get("type").unwrap_or("").to_string(),
            looping: flag("looping"),
            use_bones: flag("useBones"),
            node: get("node").unwrap_or("").to_string(),
        }
    }
}

const TYPE_NAMES: [&str; 8] = ["absolute", "relative", "delta", "delta3d", "additive", "mp_torso", "mp_legs", "mp_fullbody"];

/// Loads both sources and converts (APE loads the xmodel_bin bones-only).
pub fn convert_files(xanim_bin: &Path, xmodel_bin: &Path, settings: &XAnimSettings) -> DataResult<Vec<u8>> {
    convert(&XAnimSource::load(xanim_bin)?, &load_skeleton(xmodel_bin)?, settings, &xanim_bin.display().to_string())
}

/// Converts a parsed anim for one target skeleton into the exact v11 payload.
///
/// # Errors
/// What APE logs and writes no cache for: an unknown type, a 1-frame additive, a delta without exactly one animated
/// root bone.
#[allow(clippy::too_many_lines)] // one pass of XAnim_Convert, kept in its order
pub fn convert(anim: &XAnimSource, model: &[SkeletonBone], settings: &XAnimSettings, label: &str) -> DataResult<Vec<u8>> {
    let Some(type_idx) = TYPE_NAMES.iter().position(|t| *t == settings.kind) else {
        return Err(DataError::Invalid(format!("Unknown xanim type '{}' in '{label}'", settings.kind)));
    };
    let is_delta = matches!(type_idx, 2 | 7);
    let is_delta3d = type_idx == 3;
    let skip_root = (1..=4).contains(&type_idx) || type_idx == 7;
    let additive = type_idx == 4;
    let looping = settings.looping;

    let frames = &anim.frames;
    let mut n = frames.len();
    if additive {
        n -= 1;
        if n == 0 {
            return Err(DataError::Invalid(format!("Additive xanim '{label}' has only 1 frame.")));
        }
    }
    if looping && n > 1 {
        n -= 1;
    }
    let num_samples = if looping { n + 1 } else { n };

    // Name maps (std::map: duplicates -> the last index wins).
    let model_idx: HashMap<&[u8], usize> = model.iter().enumerate().map(|(j, b)| (b.name.as_slice(), j)).collect();
    let anim_idx: HashMap<&[u8], usize> = anim.part_names.iter().enumerate().map(|(i, p)| (p.as_slice(), i)).collect();
    let node_part = anim_idx.get(settings.node.as_bytes()).copied();

    let mut m2a: Vec<Option<usize>> = vec![None; model.len()];
    for (i, name) in anim.part_names.iter().enumerate() {
        if name.as_slice() == b"tag_origin_dummy" {
            if let Some(first) = m2a.first_mut() {
                *first = Some(i);
            }
        } else if let Some(&j) = model_idx.get(name.as_slice()) {
            m2a[j] = Some(i);
        }
    }

    let mut start = 0;
    let mut root_index = None;
    if skip_root {
        let roots: Vec<usize> = (0..model.len()).filter(|&j| m2a[j].is_some() && model[j].parent < 0).collect();
        if (is_delta || is_delta3d) && roots.len() != 1 {
            return Err(DataError::Invalid(format!(
                "Not exactly one root bone for xanim '{label}' with delta or delta3d node."
            )));
        }
        root_index = roots.last().copied();
        start = root_index.map_or(0, |r| r + 1);
    }

    // Delta (root motion).
    let mut delta_q = Vec::new();
    let mut delta_t = Vec::new();
    if is_delta || is_delta3d {
        let root = root_index.unwrap_or(0);
        let Some(root_part) = m2a.get(root).copied().flatten() else {
            return Err(DataError::Invalid(format!("Root part in delta xanim '{label}' was not animated.")));
        };
        delta_q = vec![0.0f32; 4 * num_samples];
        delta_t = vec![0.0f32; 3 * num_samples];
        let mut inv = inv_part(&frames[0][root_part]);
        for f in 0..n {
            if let Some(np) = node_part {
                inv = inv_part(&frames[f][np]);
            }
            let r = &frames[f][root_part];
            delta_t[3 * f..3 * f + 3].copy_from_slice(&xform_pt(r.offset, &inv));
            delta_q[4 * f..4 * f + 4].copy_from_slice(&mat_to_quat(&mul33(&r.m, &inv.r)));
        }
        if looping {
            copy_sample0(&mut delta_q, &mut delta_t, None, n);
        }
    }

    // Bones.
    let mut out_bones = Vec::new();
    for j in start..model.len() {
        let Some(part) = m2a[j] else { continue };
        let mut q = vec![0.0f32; 4 * num_samples];
        let mut t = vec![0.0f32; 3 * num_samples];
        let mut e = vec![0.0f32; 4 * num_samples];
        let bone = &model[j];
        let parent = usize::try_from(bone.parent).ok();
        let parent_part = parent.and_then(|p| m2a.get(p).copied().flatten());
        if additive {
            convert_bone_additive(frames, bone, part, parent_part, num_samples, &mut q, &mut t);
        } else {
            convert_bone(frames, bone, part, parent_part, num_samples, &mut q, &mut t, &mut e);
        }
        if settings.use_bones
            && let Some(p) = parent
        {
            let pb = &model[p];
            let b = xform_pt(bone.offset, &inv(pb.offset, &pb.m));
            for f in 0..n {
                for k in 0..3 {
                    t[3 * f + k] -= b[k];
                }
            }
        }
        if looping {
            copy_sample0(&mut q, &mut t, Some(&mut e), n);
        }
        out_bones.push((&anim.part_names[part], q, t, e));
    }

    // Serialise (ToolsGfx_XAnim_WriteCache 0x140634940; asset_caches.md §6.3).
    let mut size = 12 + 28 * (delta_q.len() / 4) + 4 + 4 + anim.notes.len() * 132;
    size += out_bones.len() * (128 + 4 + num_samples * 44);
    let mut w = Vec::with_capacity(size);
    let f32s = |w: &mut Vec<u8>, v: &[f32]| v.iter().for_each(|f| w.extend_from_slice(&f.to_le_bytes()));
    let name = |w: &mut Vec<u8>, s: &[u8]| {
        let mut field = [0u8; 128];
        let n = s.len().min(128);
        field[..n].copy_from_slice(&s[..n]);
        w.extend_from_slice(&field);
    };
    w.extend_from_slice(&f32::from(anim.framerate).to_le_bytes());
    w.extend_from_slice(&(n as u32).to_le_bytes());
    w.extend_from_slice(&((delta_q.len() / 4) as u32).to_le_bytes());
    f32s(&mut w, &delta_q);
    f32s(&mut w, &delta_t);
    w.extend_from_slice(&(out_bones.len() as u32).to_le_bytes());
    for (bone_name, q, t, e) in &out_bones {
        name(&mut w, bone_name);
        w.extend_from_slice(&(num_samples as u32).to_le_bytes());
        f32s(&mut w, q);
        f32s(&mut w, t);
        f32s(&mut w, e);
    }
    w.extend_from_slice(&(anim.notes.len() as u32).to_le_bytes());
    let frame0 = anim.frame_numbers.first().copied().unwrap_or(0);
    for (frame, note) in &anim.notes {
        w.extend_from_slice(&frame.wrapping_sub(frame0).to_le_bytes());
        name(&mut w, note);
    }
    if w.len() != size {
        return Err(DataError::Invalid(format!("xanim payload size mismatch ({label})")));
    }
    Ok(w)
}

/// The cache file name: `<anim>_<animHash>_<model>_<modelHash>.lz4`.
pub fn cache_file_name(anim_name: &str, anim_hash: CacheHash, model_name: &str, model_hash: CacheHash) -> String {
    format!("{anim_name}_{}_{model_name}_{}.lz4", anim_hash.to_file_name(), model_hash.to_file_name())
}

/// The cache path relative to `xanims\v11`: `<anim>\<anim>_<animHash>_<model>_<Sig(xmodel_bin)>.lz4`, hashes from
/// the source files. `model_name` defaults to the xmodel_bin's file stem.
pub fn cache_relative_path(
    signatures: &Signatures,
    anim_name: &str,
    xanim_bin: &Path,
    settings: &XAnimSettings,
    xmodel_bin: &Path,
    model_name: Option<&str>,
) -> DataResult<PathBuf> {
    let anim_hash = xanim_hash(signatures.file_signature(xanim_bin)?, &settings.kind, settings.looping, settings.use_bones, &settings.node);
    let model_hash = signatures.file_signature(xmodel_bin)?;
    let stem = xmodel_bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let model_name = model_name.unwrap_or(&stem);
    Ok(PathBuf::from(anim_name).join(cache_file_name(anim_name, anim_hash, model_name, model_hash)))
}

// ---------------------------------------------------------------------------------------------------------------
// Per-bone conversion

/// XAnim_ConvertBone 0x140634D90: the parent-relative transform per source frame.
#[allow(clippy::too_many_arguments)]
fn convert_bone(
    frames: &[Vec<PartFrame>],
    bone: &SkeletonBone,
    part: usize,
    parent_part: Option<usize>,
    num_samples: usize,
    q: &mut [f32],
    t: &mut [f32],
    e: &mut [f32],
) {
    for f in 0..frames.len().min(num_samples) {
        let c = &frames[f][part];
        // Unanimated or missing parent: the bone's OWN bind transform (sic).
        let inv = match parent_part {
            Some(pp) => inv_part(&frames[f][pp]),
            None => inv(bone.offset, &bone.m),
        };
        t[3 * f..3 * f + 3].copy_from_slice(&xform_pt(c.offset, &inv));
        q[4 * f..4 * f + 4].copy_from_slice(&mat_to_quat(&mul33(&c.m, &inv.r)));
        e[4 * f..4 * f + 4].copy_from_slice(&c.extra);
    }
}

/// XAnim_ConvertBoneAdditive 0x1406350B0: frames 1..N-1 relative to frame 0.
fn convert_bone_additive(
    frames: &[Vec<PartFrame>],
    bone: &SkeletonBone,
    part: usize,
    parent_part: Option<usize>,
    num_samples: usize,
    q: &mut [f32],
    t: &mut [f32],
) {
    let v38 = inv_part(&frames[0][part]);
    let v39 = match parent_part {
        Some(pp) => world(&frames[0][pp]),
        None => Xf { r: bone.m, t: bone.offset },
    };
    let bas = mul43(&v39, &v38);
    let bas_t = transpose(&bas.r);
    for f in 1..=(frames.len() - 1).min(num_samples) {
        let v40 = world(&frames[f][part]);
        let v37 = match parent_part {
            Some(pp) => inv_part(&frames[f][pp]),
            None => inv(bone.offset, &bone.m),
        };
        let v42 = mul43(&mul43(&v40, &v37), &bas);
        t[3 * (f - 1)..3 * f].copy_from_slice(&xform_dir(v42.t, &bas_t));
        q[4 * (f - 1)..4 * f].copy_from_slice(&mat_to_quat(&v42.r));
    }
}

fn copy_sample0(q: &mut [f32], t: &mut [f32], e: Option<&mut [f32]>, n: usize) {
    q.copy_within(0..4, 4 * n);
    t.copy_within(0..3, 3 * n);
    if let Some(e) = e {
        e.copy_within(0..4, 4 * n);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// com_math.cpp helpers, with APE's exact float evaluation order.

struct Xf {
    r: Mat3,
    t: [f32; 3],
}

fn world(p: &PartFrame) -> Xf {
    Xf { r: p.m, t: p.offset }
}

fn inv_part(p: &PartFrame) -> Xf {
    inv(p.offset, &p.m)
}

/// Transpose (0x1402B13B0) + `t = (-T) * Rt` (0x1402BD770, inlined).
fn inv(o: [f32; 3], m: &Mat3) -> Xf {
    let r = transpose(m);
    let (x, y, z) = (o[0] * -1.0, o[1] * -1.0, o[2] * -1.0);
    Xf { t: [(x * r[0] + y * r[3]) + z * r[6], (x * r[1] + y * r[4]) + z * r[7], (x * r[2] + y * r[5]) + z * r[8]], r }
}

fn transpose(a: &Mat3) -> Mat3 {
    [a[0], a[3], a[6], a[1], a[4], a[7], a[2], a[5], a[8]]
}

/// 0x1402B1FE0: `p * R + t`.
fn xform_pt(p: [f32; 3], m: &Xf) -> [f32; 3] {
    let d = xform_dir(p, &m.r);
    [d[0] + m.t[0], d[1] + m.t[1], d[2] + m.t[2]]
}

/// 0x1402BD770: `p * R`.
fn xform_dir(p: [f32; 3], r: &Mat3) -> [f32; 3] {
    let [x, y, z] = p;
    [(x * r[0] + y * r[3]) + z * r[6], (x * r[1] + y * r[4]) + z * r[7], (x * r[2] + y * r[5]) + z * r[8]]
}

/// 0x1402B02A0: the 3x3 product `A * B`.
fn mul33(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut o = [0.0f32; 9];
    for row in 0..3 {
        for col in 0..3 {
            o[3 * row + col] = (a[3 * row] * b[col] + a[3 * row + 1] * b[3 + col]) + a[3 * row + 2] * b[6 + col];
        }
    }
    o
}

/// 0x1402B0F30: the 4x3 product `A * B`.
fn mul43(a: &Xf, b: &Xf) -> Xf {
    Xf { r: mul33(&a.r, &b.r), t: xform_pt(a.t, b) }
}

/// AxisToQuat (0x1402AFBD0), then the caller's `w < 0 → negate`.
fn mat_to_quat(m: &Mat3) -> [f32; 4] {
    let (a, b, c) = (m[5] - m[7], m[6] - m[2], m[1] - m[3]);
    let w0 = ((m[0] + m[4]) + m[8]) + 1.0;
    let mut r = [a, b, c, w0];
    let mut x = ((a * a + b * b) + c * c) + w0 * w0;
    if x < 1.0 {
        let (d, e, f1) = (m[2] + m[6], m[7] + m[5], ((m[8] - m[4]) - m[0]) + 1.0);
        r = [d, e, f1, c];
        x = ((d * d + e * e) + f1 * f1) + c * c;
        if x < 1.0 {
            let (g, h) = (m[3] + m[1], ((m[0] - m[4]) - m[8]) + 1.0);
            r = [h, g, d, a];
            x = ((h * h + g * g) + d * d) + a * a;
            if x < 1.0 {
                let k = ((m[4] - m[0]) - m[8]) + 1.0;
                r = [g, k, e, b];
                x = ((k * k + g * g) + e * e) + b * b;
            }
        }
    }
    let inv = 1.0 / x.sqrt();
    let mut q = [inv * r[0], inv * r[1], inv * r[2], inv * r[3]];
    if q[3] < 0.0 {
        for c in &mut q {
            *c *= -1.0;
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_part(o: [f32; 3]) -> PartFrame {
        PartFrame { offset: o, scale: [1.0; 3], m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], extra: [0.0; 4] }
    }

    fn bone(name: &str, parent: i32, o: [f32; 3]) -> SkeletonBone {
        SkeletonBone { name: name.as_bytes().to_vec(), parent, offset: o, scale: [1.0; 3], m: identity_part(o).m }
    }

    fn anim(frames: usize) -> XAnimSource {
        XAnimSource {
            framerate: 30,
            part_names: vec![b"tag_origin".to_vec(), b"j_a".to_vec()],
            frame_numbers: (0..frames as u32).map(|f| f + 10).collect(),
            frames: (0..frames).map(|f| vec![identity_part([f as f32, 0.0, 0.0]), identity_part([f as f32, 2.0, 0.0])]).collect(),
            notes: vec![(12, b"fire".to_vec())],
        }
    }

    fn settings(kind: &str, looping: bool) -> XAnimSettings {
        XAnimSettings { kind: kind.into(), looping, ..XAnimSettings::default() }
    }

    #[test]
    fn ap_data_71_types_frames_and_layout() -> DataResult<()> {
        let model = [bone("tag_origin", -1, [0.0; 3]), bone("j_a", 0, [0.0, 2.0, 0.0])];
        let a = anim(4);
        assert!(convert(&a, &model, &settings("Absolute", false), "x").is_err());
        let p = convert(&a, &model, &settings("absolute", false), "x")?;
        // fps, frames, no delta, 2 bones x 4 samples, 1 note.
        assert_eq!(p.len(), 12 + 4 + 2 * (132 + 4 * 44) + 4 + 132);
        assert_eq!(&p[..8], &[0, 0, 0xF0, 0x41, 4, 0, 0, 0]);
        let note_frame = u32::from_le_bytes([p[p.len() - 132], p[p.len() - 131], p[p.len() - 130], p[p.len() - 129]]);
        assert_eq!(note_frame, 2);
        // Looping drops a frame and stores n + 1 samples; relative skips the root.
        let l = convert(&a, &model, &settings("relative", true), "x")?;
        assert_eq!(u32::from_le_bytes([l[4], l[5], l[6], l[7]]), 3);
        assert_eq!(u32::from_le_bytes([l[12], l[13], l[14], l[15]]), 1);
        // Additive with one frame is refused; delta needs exactly one animated root.
        assert!(convert(&anim(1), &model, &settings("additive", false), "x").is_err());
        let d = convert(&a, &model, &settings("delta", false), "x")?;
        assert_eq!(u32::from_le_bytes([d[8], d[9], d[10], d[11]]), 4);
        let no_root = [bone("other", -1, [0.0; 3]), bone("j_a", 0, [0.0, 2.0, 0.0])];
        assert!(convert(&a, &no_root, &settings("delta", false), "x").is_err());
        Ok(())
    }

    #[test]
    fn ap_data_71_settings_from_gdt() {
        let f = [("type", "delta"), ("looping", " 1 "), ("useBones", "x"), ("node", "")];
        let s = XAnimSettings::from_gdt(&f);
        assert_eq!((s.kind.as_str(), s.looping, s.use_bones), ("delta", true, false));
    }
}
