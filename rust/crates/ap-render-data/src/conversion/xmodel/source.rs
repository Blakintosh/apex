//! An xmodel_bin parsed the way APE's loader does (C# `XModelSource`; `XModelBin_Parse` 0x14064F900 and its section
//! readers 0x14064E1B0..0x14064F390, AP-DATA-58): names lower-cased, normals re-normalised, colours round-tripped
//! through floats, weights sorted, per-face tangent frames computed from the unscaled positions.

use super::math;
use crate::conversion::bin_tokens::{Kind, TokenStream, latin1};
use crate::io::DataResult;

/// A 128-byte, NUL-padded name.
pub(crate) type Name = [u8; 128];

/// A bone (APE's 192-byte `XModelBone`): name, parent, offset, scale, 3x3 axis rows X/Y/Z.
#[derive(Debug, Clone)]
pub(crate) struct SrcBone {
    pub name: Name,
    pub parent: i32,
    pub offset: [f32; 3],
    pub scale: [f32; 3],
    /// Row-major 3x3: rows X, Y, Z (from the 16-bit X/Y/Z tokens).
    pub m: [f32; 9],
}

/// A vertex (APE's 144-byte record): up to 15 weights sorted by bone, then the position.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SrcVert {
    pub num_weights: usize,
    pub bones: [u32; 16],
    pub weights: [f32; 16],
    pub pos: [f32; 3],
}

/// One corner of a face (28 bytes in APE: vertex, normal, RGBA8 colour, first UV set).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SrcCorner {
    pub vert: u32,
    pub normal: [f32; 3],
    pub color: u32,
    pub uv: [f32; 2],
}

/// A face (APE's 116-byte record): object, material, 3 corners, face tangent and bitangent.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SrcFace {
    pub object: i32,
    pub material: i32,
    pub c: [SrcCorner; 3],
    pub tangent: [f32; 3],
    pub bitangent: [f32; 3],
}

#[derive(Debug, Clone, Default)]
pub(crate) struct XModelSource {
    pub siege: bool,
    pub bones: Vec<SrcBone>,
    pub verts: Vec<SrcVert>,
    pub faces: Vec<SrcFace>,
    pub objects: Vec<Name>,
    pub materials: Vec<Name>,
}

/// `ToLowerInvariant` over Latin-1: A-Z and À-Þ (but not ×) move up by 32.
pub(crate) fn latin1_lower(b: u8) -> u8 {
    if b.is_ascii_uppercase() || ((0xC0..=0xDE).contains(&b) && b != 0xD7) { b + 32 } else { b }
}

/// A name lower-cased into a 128-byte field (at most 127 bytes kept).
pub(crate) fn name128(s: &[u8]) -> Name {
    let mut b = [0u8; 128];
    for (d, &c) in b.iter_mut().zip(s.iter().take(127)) {
        *d = latin1_lower(c);
    }
    b
}

/// The name's text up to its first NUL.
pub(crate) fn name_of(b: &Name) -> &[u8] {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    &b[..n]
}

impl XModelSource {
    /// Parses an xmodel_bin payload. `bones_only` stops after the bone transforms.
    pub fn parse(data: &[u8], label: &str, bones_only: bool) -> DataResult<XModelSource> {
        let mut ts = TokenStream::new(data, label);
        let mut m = XModelSource::default();
        ts.expect("MODEL", None)?;
        let version = ts.expect("VERSION", None)?.i0;
        if version > 7 {
            return Err(ts.error(format_args!("expecting version 7 but found version {version}.")));
        }
        read_bones(&mut ts, &mut m)?;
        if bones_only {
            return Ok(m);
        }
        read_verts(&mut ts, &mut m)?;
        read_faces(&mut ts, &mut m)?;

        // Objects (0x14064EE10).
        let num_objects = ts.expect("NUMOBJECTS", None)?.i0;
        for i in 0..num_objects {
            let t = ts.expect("OBJECT", None)?;
            if t.i0 != i {
                return Err(ts.error("object number out of sync."));
            }
            m.objects.push(name128(&t.s));
        }

        // Materials (0x14064EF40): the name, then 12 appearance tokens the mesh doesn't use.
        let num_materials = ts.expect("NUMMATERIALS", None)?.i0;
        for i in 0..num_materials {
            let t = ts.expect("MATERIAL", None)?;
            if t.i0 != i {
                return Err(ts.error("material number out of sync."));
            }
            m.materials.push(name128(&t.s));
            for name in [
                "COLOR",
                "TRANSPARENCY",
                "AMBIENTCOLOR",
                "INCANDESCENCE",
                "COEFFS",
                "GLOW",
                "REFRACTIVE",
                "SPECULARCOLOR",
                "REFLECTIVECOLOR",
                "REFLECTIVE",
                "BLINN",
                "PHONG",
            ] {
                ts.expect(name, None)?;
            }
        }

        // Siege bones (0x14064F390): optional.
        if ts.next_is("NUMSBONES", None)? {
            read_siege(&mut ts, &mut m)?;
        }
        Ok(m)
    }
}

/// Bones (0x14064E1B0) and their transforms (0x14064E340).
fn read_bones(ts: &mut TokenStream<'_>, m: &mut XModelSource) -> DataResult<()> {
    let num_bones = ts.expect("NUMBONES", None)?.i0;
    if num_bones > 0x2000 {
        return Err(ts.error("too many bones."));
    }
    if ts.next_is("NUMCOSMETICBONES", None)? {
        ts.next()?;
    }
    for i in 0..num_bones {
        let t = ts.expect("BONE", Some(Kind::BoneInfo))?;
        if t.i0 != i {
            return Err(ts.error(format_args!("bone number {} out of sync.", t.i0)));
        }
        if t.i1 < -1 || t.i1 >= num_bones {
            return Err(ts.error(format_args!("parent bone out of range for bone {i}.")));
        }
        m.bones.push(SrcBone { name: name128(&t.s), parent: t.i1, offset: [0.0; 3], scale: [1.0; 3], m: [0.0; 9] });
    }
    for i in 0..num_bones {
        if ts.expect("BONE", Some(Kind::UShort))?.i0 != i {
            return Err(ts.error("bone number out of sync."));
        }
        let o = ts.expect("OFFSET", None)?.f;
        let scale = if ts.next_is("SCALE", None)? { ts.next()?.map(|s| [s.f[0], s.f[1], s.f[2]]) } else { None };
        let x = ts.expect("X", None)?.f;
        let y = ts.expect("Y", None)?.f;
        let z = ts.expect("Z", None)?.f;
        let b = &mut m.bones[i as usize];
        b.offset = [o[0], o[1], o[2]];
        if let Some(s) = scale {
            b.scale = s;
        }
        b.m = [x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2]];
    }
    Ok(())
}

/// Vertices (0x14064E5A0).
fn read_verts(ts: &mut TokenStream<'_>, m: &mut XModelSource) -> DataResult<()> {
    let num_verts = if ts.next_is("NUMVERTS32", None)? {
        ts.next()?.map_or(0, |t| t.i0)
    } else {
        ts.expect("NUMVERTS", None)?.i0
    };
    let num_bones = m.bones.len();
    m.verts.reserve((num_verts.max(0) as usize).min(ts.remaining() / 16));
    for i in 0..num_verts {
        match ts.next()? {
            Some(t) if t.is("VERT") || t.is("VERT32") => {
                if t.i0 != i {
                    return Err(ts.error("vertex number out of sync."));
                }
            }
            _ => return Err(ts.error("expecting VERT or VERT32 token.")),
        }
        let o = ts.expect("OFFSET", None)?.f;
        let mut v = SrcVert { pos: [o[0], o[1], o[2]], ..SrcVert::default() };
        let n = ts.expect("BONES", None)?.i0;
        if n >= 16 {
            return Err(ts.error(format_args!("vertex {i} has too many bones.")));
        }
        v.num_weights = n.max(0) as usize;
        for k in 0..v.num_weights {
            let w = ts.expect("BONE", Some(Kind::BoneWeight))?;
            if w.i0 as usize >= num_bones {
                return Err(ts.error(format_args!("vertex {k} has bad bone.")));
            }
            if w.f[0] < 0.0 {
                return Err(ts.error(format_args!("vertex {k} has negative weight.")));
            }
            v.bones[k] = w.i0 as u32;
            v.weights[k] = w.f[0];
        }
        sort_weights(&mut v, false);
        m.verts.push(v);
    }
    Ok(())
}

/// Faces (0x14064E930), then each face's tangent frame from the unscaled positions.
fn read_faces(ts: &mut TokenStream<'_>, m: &mut XModelSource) -> DataResult<()> {
    let num_faces = ts.expect("NUMFACES", None)?.i0;
    let num_verts = m.verts.len();
    m.faces.reserve((num_faces.max(0) as usize).min(ts.remaining() / 16));
    for _ in 0..num_faces {
        let mut face = match ts.next()? {
            Some(t) if t.is("TRI") || t.is("TRI16") => SrcFace { object: t.i0, material: t.i1, ..SrcFace::default() },
            _ => return Err(ts.error("expecting TRI or TRI16 token.")),
        };
        for cr in &mut face.c {
            let vt = match ts.next()? {
                Some(t) if t.is("VERT") || t.is("VERT32") => t.i0,
                _ => return Err(ts.error("expecting VERT or VERT32 token.")),
            };
            if vt as u32 as usize >= num_verts {
                return Err(ts.error("vertex index out of range."));
            }
            cr.vert = vt as u32;
            let n = ts.expect("NORMAL", None)?.f;
            let len = (n[1] * n[1] + n[0] * n[0] + n[2] * n[2]).sqrt();
            let d = if -len < 0.0 { len } else { 1.0 };
            let inv = 1.0 / d;
            if len == 0.0 {
                return Err(ts.error("vertex normal is 0."));
            }
            cr.normal = [n[0] * inv, n[1] * inv, n[2] * inv];
            let col = ts.expect("COLOR", None)?.f;
            cr.color = pack_color(col[0]) | (pack_color(col[1]) << 8) | (pack_color(col[2]) << 16) | (pack_color(col[3]) << 24);
            let uv = ts.expect("UV", None)?;
            if uv.i0 == 0 {
                return Err(ts.error("expecting at least one UV channel."));
            }
            cr.uv = [uv.f[0], uv.f[1]];
        }
        m.faces.push(face);
    }
    for face in &mut m.faces {
        let p = |c: &SrcCorner| m.verts[c.vert as usize].pos;
        let (t, b) = math::face_tangents(p(&face.c[0]), p(&face.c[1]), p(&face.c[2]), face.c[0].uv, face.c[1].uv, face.c[2].uv);
        face.tangent = t;
        face.bitangent = b;
    }
    Ok(())
}

/// Siege bones (0x14064F390). The bone array is resized in place: bone 0 keeps its 128-byte buffer, so the siege
/// bone 0 name is copied over the old one and the old name's tail survives after the terminator (it reaches the cache).
fn read_siege(ts: &mut TokenStream<'_>, m: &mut XModelSource) -> DataResult<()> {
    let n = ts.next()?.map_or(0, |t| t.i0);
    m.siege = true;
    if n > 0x2000 {
        return Err(ts.error("too many bones."));
    }
    if m.bones.len() != 1 {
        return Err(ts.error("this model already has bones; you can't have both regular and siege bones."));
    }
    let old_name0 = m.bones[0].name;
    m.bones.clear();
    for i in 0..n {
        let t = ts.expect("BONE", Some(Kind::BoneInfo))?;
        if t.i0 != i {
            return Err(ts.error(format_args!("bone number {} out of sync.", t.i0)));
        }
        let name = if i == 0 { overwrite_name(&old_name0, &t.s) } else { name128(&t.s) };
        if ts.next_is("OFFSET", None)? {
            ts.next()?;
            ts.expect("QUATERNION", None)?;
        }
        m.bones.push(SrcBone {
            name,
            parent: t.i1,
            offset: [0.0; 3],
            scale: [1.0; 3],
            m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        });
    }
    let nw = ts.expect("NUMSWEIGHTS", None)?.i0;
    if nw < 0 || nw as usize != m.verts.len() {
        return Err(ts.error("number of model verts and siege weights out of sync."));
    }
    for i in 0..m.verts.len() {
        if ts.next()?.map(|t| t.i0) != Some(i as i32) {
            return Err(ts.error("vert out of sync."));
        }
        let count = ts.expect("BONES", None)?.i0;
        // C# indexed its 16-entry weight array without a check here and failed with an index exception.
        if !(0..16).contains(&count) {
            return Err(ts.error(format_args!("siege vertex {i} has too many bones.")));
        }
        let v = &mut m.verts[i];
        v.num_weights = count as usize;
        for k in 0..v.num_weights {
            let w = ts.expect("BONE", Some(Kind::BoneWeight))?;
            v.bones[k] = w.i0 as u32;
            v.weights[k] = w.f[0];
        }
        sort_weights(v, true);
    }
    Ok(())
}

fn overwrite_name(old: &Name, s: &[u8]) -> Name {
    let mut b = *old;
    let n = s.len().min(127);
    for (d, &c) in b.iter_mut().zip(&s[..n]) {
        *d = latin1_lower(c);
    }
    // The token reader copies the string with its NUL padding to a 4-byte boundary.
    let padded = ((n + 1 + 3) & !3).min(128);
    b[n..padded].fill(0);
    b
}

/// `std::sort` of the weights: regular models by (bone ascending, weight descending) (0x140652280), siege weights
/// by (weight descending, bone ascending) (0x140652360). With at most 15 entries MSVC's sort is an insertion sort.
fn sort_weights(v: &mut SrcVert, siege: bool) {
    for i in 1..v.num_weights {
        let (b, w) = (v.bones[i], v.weights[i]);
        let mut j = i;
        while j > 0
            && if siege {
                if w == v.weights[j - 1] { b < v.bones[j - 1] } else { w > v.weights[j - 1] }
            } else if b == v.bones[j - 1] {
                w > v.weights[j - 1]
            } else {
                b < v.bones[j - 1]
            }
        {
            v.bones[j] = v.bones[j - 1];
            v.weights[j] = v.weights[j - 1];
            j -= 1;
        }
        v.bones[j] = b;
        v.weights[j] = w;
    }
}

/// A float colour channel to a byte: `clamp((int)floorf(x*255 + 0.5), 0, 255)` (0x1403ACEB0).
fn pack_color(x: f32) -> u32 {
    let v = (x * 255.0 + 0.5).floor() as i32;
    v.clamp(0, 255) as u32
}

/// The material names of an xmodel_bin's surfaces: non-empty, distinct ignoring case, sorted ordinally (C#
/// `XModelMaterials`, what an xmodel's skinOverride replaces; AP-DATA-67).
pub(crate) fn distinct_material_names(src: &XModelSource) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for m in &src.materials {
        let name = latin1(name_of(m));
        let upper = name.to_uppercase();
        if !name.is_empty() && !seen.contains(&upper) {
            seen.push(upper);
            out.push(name);
        }
    }
    out.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    out
}
