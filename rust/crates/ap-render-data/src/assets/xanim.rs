//! The xanim v11 cache (C# `XAnimData`) and the xbin v1 cache (C# `XBinCache`).

use std::path::Path;

use super::error::{PayloadReader, Result};
use super::math::{Quat, Vec3};
use super::reader::ByteReader;

/// One animated bone of an xanim cache: parent-relative samples per frame.
#[derive(Clone, Debug)]
pub struct XAnimBone {
    pub name: String,
    pub rotations: Vec<Quat>,
    pub translations: Vec<Vec3>,
    /// 16 bytes per sample, all zero in every file seen (unknown channel).
    pub extra: Vec<u8>,
}

/// A notetrack (frame, name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XAnimNote {
    pub frame: u32,
    pub name: String,
}

/// A parsed xanim v11 cache file (an anim retargeted onto one model's skeleton).
#[derive(Clone, Debug)]
pub struct XAnimData {
    pub framerate: f32,
    /// Authored frame count; looping anims store one extra sample.
    pub frame_count: u32,
    /// Root-motion (tag_origin delta) rotations per sample.
    pub delta_rotations: Vec<Quat>,
    /// Root-motion translations per sample.
    pub delta_translations: Vec<Vec3>,
    /// Bones in the model's local-bone order (model bones minus tag_origin).
    pub bones: Vec<XAnimBone>,
    pub notetracks: Vec<XAnimNote>,
}

impl XAnimData {
    pub fn sample_count(&self) -> usize {
        self.delta_rotations.len()
    }

    /// Parses an xanim v11 payload.
    pub fn parse(data: &[u8], label: &str) -> Result<XAnimData> {
        let mut r = ByteReader::new(data, label);
        let framerate = r.f32()?;
        let frame_count = r.u32()?;
        let n = r.count(28)?;
        let delta_rotations = read_quats(&mut r, n)?;
        let delta_translations = read_vecs(&mut r, n)?;

        let bone_count = r.count(132)?;
        let mut bones = Vec::with_capacity(bone_count);
        for _ in 0..bone_count {
            let name = r.fixed_string(128)?;
            let samples = r.count(44)?;
            bones.push(XAnimBone {
                name,
                rotations: read_quats(&mut r, samples)?,
                translations: read_vecs(&mut r, samples)?,
                extra: r.bytes(samples * 16)?,
            });
        }

        let note_count = r.count(132)?;
        let mut notetracks = Vec::with_capacity(note_count);
        for _ in 0..note_count {
            let frame = r.u32()?;
            notetracks.push(XAnimNote { frame, name: r.fixed_string(128)? });
        }
        r.expect_end()?;

        Ok(XAnimData { framerate, frame_count, delta_rotations, delta_translations, bones, notetracks })
    }

    /// Loads and parses an xanim cache file.
    pub fn load(path: &Path, reader: &dyn PayloadReader) -> Result<XAnimData> {
        let payload = reader.read_payload(path)?;
        XAnimData::parse(&payload, &path.to_string_lossy())
    }
}

fn read_quats(r: &mut ByteReader<'_>, n: usize) -> Result<Vec<Quat>> {
    (0..n).map(|_| r.quat()).collect()
}

fn read_vecs(r: &mut ByteReader<'_>, n: usize) -> Result<Vec<Vec3>> {
    (0..n).map(|_| r.vec3()).collect()
}

/// The xbin v1 cache: an xmodel_bin's material list (`u32 n; char name[n][128]`).
pub struct XBinCache;

impl XBinCache {
    pub fn parse(data: &[u8], label: &str) -> Result<Vec<String>> {
        let mut r = ByteReader::new(data, label);
        let n = r.count(128)?;
        let list = (0..n).map(|_| r.fixed_string(128)).collect::<Result<Vec<_>>>()?;
        r.expect_end()?;
        Ok(list)
    }

    pub fn load(path: &Path, reader: &dyn PayloadReader) -> Result<Vec<String>> {
        let payload = reader.read_payload(path)?;
        XBinCache::parse(&payload, &path.to_string_lossy())
    }
}
