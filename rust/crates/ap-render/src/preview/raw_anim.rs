//! An xanim's export file read for the preview (C# `AnimReader`, `PreviewAnim`): `.xanim_bin` and `.xanim_export`, in
//! BO3 space (Z up, inches), each part's model-space transform per frame, and its notetracks. A text export is read
//! leniently: what parsed before a bad line is kept, and the problem is said in a few words for the stats line.

use std::path::Path;

use ap_render_data::animation::{WorldSpaceClip, WorldSpaceFrame, WorldSpaceRoot};
use ap_render_data::assets::math::{Quat, Vec3};
use ap_render_data::assets::xanim::XAnimNote;
use ap_render_data::conversion::xanim::XAnimSource;

/// Rows X, Y, Z of a part's rotation.
pub type Rows = [[f32; 3]; 3];

#[derive(Clone, Debug)]
pub struct RawFrame {
    pub positions: Vec<Vec3>,
    pub rotations: Vec<Rows>,
}

impl RawFrame {
    fn new(parts: usize) -> RawFrame {
        RawFrame { positions: vec![Vec3::ZERO; parts], rotations: vec![IDENTITY_ROWS; parts] }
    }
}

const IDENTITY_ROWS: Rows = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// A parsed export.
#[derive(Clone, Debug)]
pub struct RawAnim {
    pub part_names: Vec<String>,
    pub frame_rate: f32,
    pub frames: Vec<RawFrame>,
    /// (name, frame) as written.
    pub notetracks: Vec<(String, i32)>,
    /// What couldn't be read (lower case, for the stats line), or `None` when it read it all.
    pub read_problem: Option<String>,
}

impl Default for RawAnim {
    fn default() -> Self {
        RawAnim { part_names: Vec::new(), frame_rate: 30.0, frames: Vec::new(), notetracks: Vec::new(), read_problem: None }
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Reads `path` (`None` when it isn't there or isn't an xanim export).
pub fn load(path: &Path) -> Option<RawAnim> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "xanim_bin" => Some(from_bin(path)),
        "xanim_export" => {
            let bytes = std::fs::read(path).ok()?;
            Some(parse_export(&String::from_utf8_lossy(&bytes)))
        }
        _ => None,
    }
}

fn from_bin(path: &Path) -> RawAnim {
    let Ok(src) = XAnimSource::load(path) else {
        return RawAnim { read_problem: Some("file unreadable".into()), ..RawAnim::default() };
    };
    let frames = src
        .frames
        .iter()
        .map(|parts| RawFrame {
            positions: parts.iter().map(|p| Vec3::new(p.offset[0], p.offset[1], p.offset[2])).collect(),
            rotations: parts.iter().map(|p| [[p.m[0], p.m[1], p.m[2]], [p.m[3], p.m[4], p.m[5]], [p.m[6], p.m[7], p.m[8]]]).collect(),
        })
        .collect();
    RawAnim {
        part_names: src.part_names.iter().map(|n| latin1(n)).collect(),
        frame_rate: if src.framerate > 0 { f32::from(src.framerate) } else { 30.0 },
        frames,
        notetracks: src.notes.iter().map(|(f, n)| (latin1(n), i32::try_from(*f).unwrap_or(i32::MAX))).collect(),
        read_problem: None,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Header,
    Frames,
    Notes,
}

fn numbers(rest: &str) -> Vec<f32> {
    rest.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).filter_map(|s| s.parse::<f32>().ok()).collect()
}

fn vec3(rest: &str) -> Option<[f32; 3]> {
    match numbers(rest).as_slice() {
        [x, y, z, ..] => Some([*x, *y, *z]),
        _ => None,
    }
}

/// `"name"` after an index, if the line has one.
fn quoted(rest: &str) -> Option<String> {
    let start = rest.find('"')?;
    let end = rest[start + 1..].find('"')?;
    Some(rest[start + 1..start + 1 + end].to_owned())
}

fn leading_int(rest: &str) -> Option<i64> {
    rest.split_whitespace().next()?.trim_end_matches(',').parse().ok()
}

/// Parses `XANIM_EXPORT` (v3) text.
pub fn parse_export(text: &str) -> RawAnim {
    let mut anim = RawAnim::default();
    let mut section = Section::Header;
    let mut part: Option<usize> = None;
    let mut rows = IDENTITY_ROWS;
    let mut bad = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (token, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match token {
            "NUMPARTS" => section = Section::Header,
            "PART" => {
                let Some(index) = leading_int(rest).and_then(|i| usize::try_from(i).ok()) else {
                    bad = true;
                    break;
                };
                match section {
                    Section::Header => {
                        let name = quoted(rest).unwrap_or_else(|| format!("part_{}", index.max(anim.part_names.len())));
                        if anim.part_names.len() <= index {
                            anim.part_names.resize(index + 1, String::new());
                        }
                        anim.part_names[index] = name;
                    }
                    Section::Frames => {
                        part = Some(index);
                        rows = IDENTITY_ROWS;
                    }
                    Section::Notes => {}
                }
            }
            "FRAMERATE" => {
                if let Some(f) = numbers(rest).first().filter(|f| **f > 0.0) {
                    anim.frame_rate = *f;
                }
            }
            "NOTETRACKS" => section = Section::Notes,
            "FRAME" => match quoted(rest) {
                Some(name) => {
                    section = Section::Notes;
                    let frame = leading_int(rest).and_then(|f| i32::try_from(f).ok()).unwrap_or(0);
                    anim.notetracks.push((name, frame));
                }
                None if section != Section::Notes => {
                    section = Section::Frames;
                    anim.frames.push(RawFrame::new(anim.part_names.len().max(1)));
                    part = None;
                }
                None => {}
            },
            "OFFSET" if section == Section::Frames => {
                let Some(v) = vec3(rest) else {
                    bad = true;
                    break;
                };
                if let (Some(f), Some(p)) = (anim.frames.last_mut(), part)
                    && p < f.positions.len()
                {
                    f.positions[p] = Vec3::new(v[0], v[1], v[2]);
                }
            }
            "X" | "Y" | "Z" if section == Section::Frames => {
                let Some(v) = vec3(rest) else {
                    bad = true;
                    break;
                };
                let row = match token {
                    "X" => 0,
                    "Y" => 1,
                    _ => 2,
                };
                rows[row] = v;
                if row == 2
                    && let (Some(f), Some(p)) = (anim.frames.last_mut(), part)
                    && p < f.rotations.len()
                {
                    f.rotations[p] = rows;
                }
            }
            _ => {}
        }
    }
    if bad {
        anim.read_problem = Some(match section {
            Section::Notes => "notetracks could not be read".to_owned(),
            _ if anim.frames.is_empty() => "file unreadable".to_owned(),
            _ => format!("file unreadable after frame {}", anim.frames.len()),
        });
    }
    anim
}

/// `System.Numerics.Quaternion.CreateFromRotationMatrix` of a row-vector rotation (rows X, Y, Z).
pub fn quat_from_rows(m: &Rows) -> Quat {
    let (m11, m12, m13) = (m[0][0], m[0][1], m[0][2]);
    let (m21, m22, m23) = (m[1][0], m[1][1], m[1][2]);
    let (m31, m32, m33) = (m[2][0], m[2][1], m[2][2]);
    let trace = m11 + m22 + m33;
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt();
        let w = s * 0.5;
        let s = 0.5 / s;
        Quat::new((m23 - m32) * s, (m31 - m13) * s, (m12 - m21) * s, w)
    } else if m11 >= m22 && m11 >= m33 {
        let s = (1.0 + m11 - m22 - m33).sqrt();
        let inv = 0.5 / s;
        Quat::new(0.5 * s, (m12 + m21) * inv, (m13 + m31) * inv, (m23 - m32) * inv)
    } else if m22 > m33 {
        let s = (1.0 + m22 - m11 - m33).sqrt();
        let inv = 0.5 / s;
        Quat::new((m21 + m12) * inv, 0.5 * s, (m32 + m23) * inv, (m31 - m13) * inv)
    } else {
        let s = (1.0 + m33 - m11 - m22).sqrt();
        let inv = 0.5 / s;
        Quat::new((m31 + m13) * inv, (m32 + m23) * inv, 0.5 * s, (m12 - m21) * inv)
    }
}

/// The export as a model-space clip (C# `AnimPreviewSource.FromRaw`): a looping anim drops its closing copy of frame 0,
/// as APE does.
pub fn to_clip(anim: &RawAnim, looping: bool, root: WorldSpaceRoot) -> WorldSpaceClip {
    let mut count = anim.frames.len();
    if looping && count > 1 {
        count -= 1;
    }
    let frames = anim.frames[..count]
        .iter()
        .map(|f| WorldSpaceFrame { rotations: f.rotations.iter().map(|r| quat_from_rows(r).normalize()).collect(), positions: f.positions.clone() })
        .collect();
    let notes = anim
        .notetracks
        .iter()
        .map(|(name, frame)| XAnimNote { frame: u32::try_from((*frame).max(0)).unwrap_or(0), name: name.clone() })
        .collect();
    WorldSpaceClip::new(anim.part_names.clone(), anim.frame_rate, frames, notes).with_root(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_render_data::animation::AnimClip as _;

    const EXPORT: &str = "// test\nANIMATION\nVERSION 3\n\nNUMPARTS 2\nPART 0 \"tag_origin\"\nPART 1 \"j_gun\"\n\nFRAMERATE 24\nNUMFRAMES 2\n\
FRAME 0\nPART 0\nOFFSET 0.0, 0.0, 0.0\nSCALE 1, 1, 1\nX 1, 0, 0\nY 0, 1, 0\nZ 0, 0, 1\nPART 1\nOFFSET 1.0, 2.0, 3.0\nX 0, 1, 0\nY -1, 0, 0\nZ 0, 0, 1\n\
FRAME 1\nPART 0\nOFFSET 0, 0, 0\nX 1, 0, 0\nY 0, 1, 0\nZ 0, 0, 1\nPART 1\nOFFSET 2, 2, 3\nX 1, 0, 0\nY 0, 1, 0\nZ 0, 0, 1\n\
NOTETRACKS\nPART 0\nNUMTRACKS 1\nNOTETRACK 0\nNUMKEYS 2\nFRAME 0 \"start\"\nFRAME 1 \"end\"\n";

    #[test]
    fn ap_prev_25_an_export_reads_parts_frames_and_notes() {
        let a = parse_export(EXPORT);
        assert_eq!(a.part_names, ["tag_origin", "j_gun"]);
        assert_eq!(a.frame_rate, 24.0);
        assert_eq!(a.frames.len(), 2);
        assert_eq!(a.frames[0].positions[1], Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(a.frames[0].rotations[1], [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(a.notetracks, [("start".to_owned(), 0), ("end".to_owned(), 1)]);
        assert_eq!(a.read_problem, None);
        let looping = to_clip(&a, true, WorldSpaceRoot::Absolute);
        assert_eq!(looping.frame_count(), 1);
        assert_eq!(to_clip(&a, false, WorldSpaceRoot::Absolute).frame_count(), 2);
    }

    #[test]
    fn ap_prev_25_a_bad_line_keeps_what_parsed_and_says_so() {
        let cut = EXPORT.replace("OFFSET 2, 2, 3", "OFFSET oops");
        let a = parse_export(&cut);
        assert_eq!(a.frames.len(), 2);
        assert_eq!(a.read_problem.as_deref(), Some("file unreadable after frame 2"));
    }

    #[test]
    fn quaternions_match_system_numerics() {
        let q = quat_from_rows(&IDENTITY_ROWS);
        assert_eq!(q, Quat::new(0.0, 0.0, 0.0, 1.0));
        // 90° about Z (row vectors): X row = (0, 1, 0).
        let q = quat_from_rows(&[[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]).normalize();
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert!((q.z - h).abs() < 1e-6 && (q.w - h).abs() < 1e-6, "{q:?}");
    }
}
