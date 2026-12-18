//! xmodel_bin → the payloads APE caches under `ToolsGfx\xmeshes\v39` and `ToolsGfx\xbins\v1` (C# `XModelConverter`,
//! `XMeshConverter`; asset_caches.md §6.2/§6.4, conversion.md §1; AP-DATA-55, AP-DATA-58..61, AP-DATA-64..67).
//!
//! Pure: reads the source file, writes nothing, safe to call from any thread. Only `*.xmodel_bin` converts, as in
//! 0.4.4 (`xmodel_export` text is refused), and only authored LODs (100%): APE's own autogen decimator isn't ported.

mod math;
mod mesh;
mod process;
mod source;
mod vcache;
mod writer;

use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::conversion::bin_tokens::{latin1, read_bin_file};
use crate::hashing::{CacheHash, Signatures, XModelLodParameters, xmesh_hash};
use crate::io::{ByteReader, DataError, DataResult};
use source::{XModelSource, name_of};
use writer::{Bones, BuiltMesh};

fn is_xmodel_bin(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmodel_bin"))
}

fn load(path: &Path, bones_only: bool) -> DataResult<XModelSource> {
    let data = read_bin_file(path)?;
    XModelSource::parse(&data, &path.display().to_string(), bones_only)
}

/// The xmesh v39 payload of one LOD.
///
/// `percent` is 100 for an authored LOD; below that the LOD would be simplified from `lod0` (its face count sets the
/// target, `max(16, faces × percent × 0.0099999998)`), which APE does and this port doesn't: it is
/// [`DataError::Unsupported`], as in 0.4.4 (AP-DATA-65). Auto LODs come from APE's or Dragon's caches.
pub fn convert_xmesh(xmodel_bin: &Path, parameters: XModelLodParameters, percent: u32, lod0: Option<&Path>) -> DataResult<Vec<u8>> {
    if !is_xmodel_bin(xmodel_bin) {
        return Err(DataError::Unsupported(format!("Unsupported xmodel file format '{}'.", xmodel_bin.display())));
    }
    let src = load(xmodel_bin, false)?;
    if percent < 100 {
        let lod0_faces = match lod0 {
            Some(p) => load(p, false)?.faces.len(),
            None => src.faces.len(),
        };
        // 0.01 is the float the exe stores as 0.0099999998.
        let frac = (percent as f32 * 0.01).clamp(0.0, 1.0);
        let target = ((lod0_faces as f32 * frac) as i64).max(16);
        return Err(DataError::Unsupported(format!(
            "Autogen LOD simplification ({percent}%, target {target} faces) is not implemented."
        )));
    }
    let label = xmodel_bin.display().to_string();
    Ok(writer::write(&convert(src, parameters.scale, false, &label)?))
}

/// [`convert_xmesh`] of an authored LOD over an xmodel_bin's file bytes.
pub fn convert_xmesh_bytes(xmodel_bin_file: &[u8], label: &str, scale: f32) -> DataResult<Vec<u8>> {
    let data = crate::conversion::bin_tokens::decompress_bin(xmodel_bin_file, label)?;
    let src = XModelSource::parse(&data, label, false)?;
    Ok(writer::write(&convert(src, scale, false, label)?))
}

/// The skeleton of an xmodel_bin as an xmesh payload without surfaces (bones, local bones and base matrices computed
/// exactly as [`convert_xmesh`] does). For bones-only models such as the `*_skeleton.xmodel_bin` an xanim is exported
/// against, which APE can't convert ("no surfaces") and so never caches. Not written anywhere.
pub fn convert_skeleton(xmodel_bin: &Path, parameters: XModelLodParameters) -> DataResult<Vec<u8>> {
    let src = load(xmodel_bin, true)?;
    let label = xmodel_bin.display().to_string();
    Ok(writer::write(&convert(src, parameters.scale, true, &label)?))
}

fn convert(mut src: XModelSource, scale: f32, skeleton_only: bool, label: &str) -> DataResult<BuiltMesh> {
    if scale != 1.0 {
        for b in &mut src.bones {
            b.offset = [scale * b.offset[0], scale * b.offset[1], scale * b.offset[2]];
        }
        for v in &mut src.verts {
            v.pos = [scale * v.pos[0], scale * v.pos[1], scale * v.pos[2]];
        }
    }
    // Bones in model space: name, parent, quaternion from the axis (w ≥ 0), offset.
    let bones = Bones {
        names: src.bones.iter().map(|b| b.name).collect(),
        parents: src.bones.iter().map(|b| b.parent).collect(),
        quats: src.bones.iter().map(|b| math::axis_to_quat_positive_w(&b.m)).collect(),
        trans: src.bones.iter().map(|b| b.offset).collect(),
    };
    let mut surfaces = if skeleton_only { Vec::new() } else { mesh::build_surfaces(&mut src)? };
    if surfaces.is_empty() && !skeleton_only {
        return Err(DataError::Invalid(format!("Failed converting xmodel file: no surfaces. ({label})")));
    }
    surfaces.par_iter_mut().try_for_each(|s| process::process_surface(&src, s))?;
    let local = process::build_local_bones(&src)?;
    let bone_bounds = process::build_bone_bounds(local.base_mats.len(), &surfaces)?;
    let avg_tri_area = if surfaces.is_empty() { 0.0 } else { process::average_triangle_area(&surfaces) };
    Ok(BuiltMesh { bones, surfaces, local, avg_tri_area, siege: src.siege, bone_bounds })
}

/// The xbin v1 payload (0x14067E970): `u32 n` × the xmodel_bin's material names, lower-cased, 128 bytes each.
pub fn convert_xbin(xmodel_bin: &Path) -> DataResult<Vec<u8>> {
    let src = load(xmodel_bin, false)?;
    let mut out = Vec::with_capacity(4 + 128 * src.materials.len());
    out.extend_from_slice(&(src.materials.len() as u32).to_le_bytes());
    for m in &src.materials {
        out.extend_from_slice(m);
    }
    Ok(out)
}

/// The material names of an xbin payload (Latin-1, up to each NUL).
pub fn read_xbin_materials(payload: &[u8], label: &str) -> DataResult<Vec<String>> {
    let mut r = ByteReader::new(payload, label);
    let n = r.count(128)?;
    (0..n).map(|_| r.fixed_string(128)).collect()
}

/// An xmodel_bin's surface material names: non-empty, distinct ignoring case, sorted ordinally (what an xmodel's
/// skinOverride replaces). Reads the whole file: call it off the UI thread.
pub fn model_materials(xmodel_bin: &Path) -> DataResult<Vec<String>> {
    Ok(source::distinct_material_names(&load(xmodel_bin, false)?))
}

fn lower_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// An xmesh's cache path relative to `xmeshes\v39`: `<lower(stem)>\pct<P>_<hash>.lz4`. `autogen_source` is the LOD0
/// file of an autogen LOD (its signature counts only when it exists, as in APE).
pub fn xmesh_cache_relative_path(
    signatures: &Signatures,
    xmodel_bin: &Path,
    parameters: XModelLodParameters,
    percent: u32,
    autogen_source: Option<&Path>,
) -> DataResult<PathBuf> {
    let sig = signatures.file_signature(xmodel_bin)?;
    let auto = match autogen_source {
        Some(p) => {
            let s = if p.is_file() { signatures.file_signature(p)? } else { CacheHash::ZERO };
            Some((p.to_string_lossy().into_owned(), s))
        }
        None => None,
    };
    let hash = xmesh_hash(sig, parameters, auto.as_ref().map(|(p, s)| (p.as_str(), *s)), None);
    Ok(PathBuf::from(lower_stem(xmodel_bin)).join(format!("pct{percent}_{}.lz4", hash.to_file_name())))
}

/// An xbin's cache path relative to `xbins\v1`: `<lower(stem)>\<Sig(xmodel_bin)>.lz4`.
pub fn xbin_cache_relative_path(signatures: &Signatures, xmodel_bin: &Path) -> DataResult<PathBuf> {
    let sig = signatures.file_signature(xmodel_bin)?;
    Ok(PathBuf::from(lower_stem(xmodel_bin)).join(format!("{}.lz4", sig.to_file_name())))
}

/// An xmodel_bin's bone names (lower-cased, as the converters see them), for skeleton matching.
pub fn bone_names(xmodel_bin: &Path) -> DataResult<Vec<String>> {
    Ok(load(xmodel_bin, true)?.bones.iter().map(|b| latin1(name_of(&b.name))).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Writes `*_BIN` tokens with the format's alignment, for synthetic test models.
    #[derive(Default)]
    pub(crate) struct Tokens(pub Vec<u8>);

    impl Tokens {
        fn align(&mut self, a: usize) {
            while !self.0.len().is_multiple_of(a) {
                self.0.push(0);
            }
        }
        pub fn tok(&mut self, hash: u16) -> &mut Self {
            self.align(4);
            self.0.extend_from_slice(&hash.to_le_bytes());
            self
        }
        pub fn u16(&mut self, v: u16) -> &mut Self {
            self.align(2);
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub fn i32(&mut self, v: i32) -> &mut Self {
            self.align(4);
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub fn f32s(&mut self, v: &[f32]) -> &mut Self {
            self.align(4);
            for f in v {
                self.0.extend_from_slice(&f.to_le_bytes());
            }
            self
        }
        pub fn v316(&mut self, v: [i16; 3]) -> &mut Self {
            self.align(2);
            for x in v {
                self.0.extend_from_slice(&x.to_le_bytes());
            }
            self
        }
        pub fn str(&mut self, s: &str) -> &mut Self {
            self.0.extend_from_slice(s.as_bytes());
            self.0.push(0);
            self.align(4);
            self
        }
        pub fn file(&self) -> Vec<u8> {
            let mut f = b"*LZ4*".to_vec();
            f.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
            f.extend_from_slice(&lz4_flex::block::compress(&self.0));
            f
        }
    }

    /// A one-bone, one-triangle xmodel_bin; `siege_weights` adds a siege section with that many weights on vertex 0.
    pub(crate) fn tiny_model(siege_weights: Option<u16>) -> Tokens {
        tiny_model_with(siege_weights, 7, 32767)
    }

    pub(crate) fn tiny_model_with(siege_weights: Option<u16>, version: u16, normal_z: i16) -> Tokens {
        let mut t = Tokens::default();
        t.tok(0x46C8).tok(0x24D1).u16(version).tok(0x76BA).u16(1);
        t.tok(0xF099).i32(0).i32(-1).str("tag_origin");
        t.tok(0xDD9A).u16(0).tok(0x9383).f32s(&[0.0; 3]);
        t.tok(0xDCFD).v316([32767, 0, 0]).tok(0xCCDC).v316([0, 32767, 0]).tok(0xFCBF).v316([0, 0, 32767]);
        t.tok(0x950D).u16(3);
        for (i, p) in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].iter().enumerate() {
            t.tok(0x8F03).u16(i as u16).tok(0x9383).f32s(p).tok(0xEA46).u16(1).tok(0xF1AB).u16(0).f32s(&[1.0]);
        }
        t.tok(0xBE92).i32(1).tok(0x6711).u16(0).u16(0);
        for (i, uv) in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].iter().enumerate() {
            t.tok(0x8F03).u16(i as u16).tok(0x89EC).v316([0, 0, normal_z]);
            t.tok(0x6DD8).i32(-1).tok(0x1AD4).u16(1).f32s(uv);
        }
        t.tok(0x62AF).u16(1).tok(0x87D4).u16(0).str("obj");
        t.tok(0xA1B2).u16(1).tok(0xA700).u16(0).str("Mtl_Test").str("").str("");
        for (hash, n) in [
            (0x6DD8u16, 0usize),
            (0x6DAB, 4),
            (0x37FF, 4),
            (0x4265, 4),
            (0xC835, 2),
            (0xFE0C, 2),
            (0x7E24, 2),
            (0x317C, 4),
            (0xE593, 4),
            (0x7D76, 2),
            (0x83C7, 2),
            (0x5CD2, 1),
        ] {
            t.tok(hash);
            if n == 0 {
                t.i32(-1);
            } else {
                t.f32s(&vec![0.5; n]);
            }
        }
        if let Some(n) = siege_weights {
            t.tok(0x1FC2).i32(1).tok(0xF099).i32(0).i32(-1).str("j_siege");
            t.tok(0xB35E).i32(3);
            for v in 0..3u16 {
                t.tok(0x8F03).u16(v).tok(0xEA46).u16(if v == 0 { n } else { 1 });
                for _ in 0..if v == 0 { n } else { 1 } {
                    t.tok(0xF1AB).u16(0).f32s(&[1.0]);
                }
            }
        }
        t
    }

    #[test]
    fn ap_data_59_tiny_model_converts() -> DataResult<()> {
        let p = convert_xmesh_bytes(&tiny_model(None).file(), "tiny", 1.0)?;
        // One bone (160 B), one surface of 3 vertices and 1 triangle, its 3 edges.
        let mut r = ByteReader::new(&p, "tiny");
        assert_eq!(r.u32()?, 1);
        r.skip(160)?;
        assert_eq!(r.u32()?, 1);
        r.skip(4)?;
        assert_eq!(r.fixed_string(128)?, "mtl_test");
        r.skip(36)?;
        assert_eq!(r.u32()?, 3);
        r.skip(3 * 104)?;
        assert_eq!(r.u32()?, 1);
        r.skip(64)?;
        assert_eq!(r.u32()?, 3);
        Ok(())
    }

    #[test]
    fn ap_data_fix_truncated_xmodel_bin_is_an_error() {
        // 0.4.4 read the token stream without bounds checks: a cut-off file failed with an index exception.
        let full = tiny_model(None).0;
        for cut in [3, 40, full.len() / 2, full.len() - 3] {
            let mut t = Tokens(full[..cut].to_vec());
            let r = convert_xmesh_bytes(&t.file(), "cut", 1.0);
            assert!(matches!(r, Err(DataError::Invalid(_))), "cut at {cut}");
            t.0.clear();
        }
    }

    #[test]
    fn ap_data_fix_siege_vertex_with_16_weights_is_refused() {
        // 0.4.4 wrote siege weights into a 16-entry array unchecked: 16 or more failed with an index exception.
        assert!(convert_xmesh_bytes(&tiny_model(Some(2)).file(), "siege", 1.0).is_ok());
        assert!(matches!(convert_xmesh_bytes(&tiny_model(Some(16)).file(), "siege", 1.0), Err(DataError::Invalid(_))));
    }

    #[test]
    fn ap_data_58_parse_limits() {
        let err = |t: Tokens| convert_xmesh_bytes(&t.file(), "t", 1.0).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err(tiny_model_with(None, 8, 32767)).contains("expecting version 7 but found version 8"));
        assert!(err(tiny_model_with(None, 7, 0)).contains("vertex normal is 0"));
        assert!(convert_xmesh_bytes(&tiny_model_with(None, 6, 32767).file(), "t", 1.0).is_ok());
    }

    #[test]
    fn ap_data_65_autogen_lods_are_not_converted() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let path = dir.path().join("tiny.xmodel_bin");
        std::fs::write(&path, tiny_model(None).file()).map_err(|e| DataError::io(&path, e))?;
        let r = convert_xmesh(&path, XModelLodParameters::default(), 25, None);
        assert!(matches!(&r, Err(DataError::Unsupported(m)) if m.contains("25%, target 16 faces")));
        assert!(matches!(convert_xmesh(&dir.path().join("x.xmodel_export"), XModelLodParameters::default(), 100, None), Err(DataError::Unsupported(_))));
        assert!(convert_xmesh(&path, XModelLodParameters::default(), 100, None).is_ok());
        Ok(())
    }

    #[test]
    fn ap_data_67_xbin_and_material_names() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let path = dir.path().join("Tiny.xmodel_bin");
        std::fs::write(&path, tiny_model(None).file()).map_err(|e| DataError::io(&path, e))?;
        let xbin = convert_xbin(&path)?;
        assert_eq!(xbin.len(), 4 + 128);
        assert_eq!(read_xbin_materials(&xbin, "t")?, vec!["mtl_test".to_string()]);
        assert_eq!(model_materials(&path)?, vec!["mtl_test".to_string()]);
        let sigs = Signatures::in_memory();
        let rel = xbin_cache_relative_path(&sigs, &path)?;
        assert_eq!(rel.parent(), Some(Path::new("tiny")));
        let mesh = xmesh_cache_relative_path(&sigs, &path, XModelLodParameters::default(), 100, None)?;
        assert!(mesh.to_string_lossy().contains("pct100_"));
        Ok(())
    }
}

