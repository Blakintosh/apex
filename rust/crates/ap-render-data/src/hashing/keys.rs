//! The hash recipes APE names its cache files with (C# `CacheKeys`; materials.md §1, asset_caches.md §0/§6).

use super::{CacheHash, Md4, ascii_bytes};

/// The shader `_deps` key (APE 0x14059C160) over the caller's ordered `(name, value)` define list:
///
/// ```text
/// h = 0
/// for (name, value): h = h.word0 == 0 ? Seeded(name) : Chain(h, name); h = Chain(h, value)
/// ```
///
/// Strings are hashed as ASCII without a terminator. An empty list gives [`CacheHash::ZERO`]. The implicit compile
/// macros (TOOLSGFX, USING_HLSL, IS_*_SHADER) are not part of the key (AP-DATA-49).
pub fn define_key<'a>(defines: impl IntoIterator<Item = (&'a str, &'a str)>) -> CacheHash {
    let mut h = CacheHash::ZERO;
    for (name, value) in defines {
        let name = ascii_bytes(name);
        h = if h.word0() == 0 { Md4::seeded(&name, 0) } else { Md4::chain(h, &name) };
        h = Md4::chain(h, &ascii_bytes(value));
    }
    h
}

/// The key of a converted xmesh (APE `ToolsGfx_XMesh_LoadOrConvert` 0x14067EBF0, AP-DATA-50):
///
/// ```text
/// h = Sig(xmodel_bin)
/// if autogen: h = Chain(h, lod0Path); h = Chain(h, Sig(lod0))
/// h = Chain(h, { i32 -1; f32 1; f32 pos; f32 normal; f32 uv; f32 color; f32 1; f32 scale })
/// ```
///
/// The LOD percent is not part of it. An auto LOD made by another decimator than APE's chains its tag after the
/// block, so its key never names a stock cache and the stock key stays as it was.
pub fn xmesh_hash(
    xmodel_bin_signature: CacheHash,
    parameters: XModelLodParameters,
    autogen_source: Option<(&str, CacheHash)>,
    algo: Option<&AutoLodAlgo>,
) -> CacheHash {
    let mut h = xmodel_bin_signature;
    if let Some((path, signature)) = autogen_source.filter(|(p, _)| !p.is_empty()) {
        h = Md4::chain(h, &ascii_bytes(path));
        h = Md4::chain(h, &signature.digest());
    }
    let mut block = [0u8; 32];
    block[..4].copy_from_slice(&(-1i32).to_le_bytes());
    let floats = [
        1.0,
        parameters.position_priority,
        parameters.normal_priority,
        parameters.uv_priority,
        parameters.color_priority,
        1.0,
        parameters.scale,
    ];
    for (i, f) in floats.iter().enumerate() {
        block[4 + 4 * i..8 + 4 * i].copy_from_slice(&f.to_le_bytes());
    }
    h = Md4::chain(h, &block);
    match algo {
        Some(a) => Md4::chain(h, a.tag().as_bytes()),
        None => h,
    }
}

/// The anim half of an xanim cache name (APE `ToolsGfx_XAnim_LoadOrConvert` 0x1406368B0, AP-DATA-52):
/// `Chain(Chain(Chain(Chain(Sig(xanim_bin), type), u8 looping), u8 useBones), node)`.
pub fn xanim_hash(xanim_bin_signature: CacheHash, kind: &str, looping: bool, use_bones: bool, node: &str) -> CacheHash {
    let h = Md4::chain(xanim_bin_signature, &ascii_bytes(kind));
    let h = Md4::chain(h, &[u8::from(looping)]);
    let h = Md4::chain(h, &[u8::from(use_bones)]);
    Md4::chain(h, &ascii_bytes(node))
}

/// An auto LOD decimator other than APE's, named as Dragon's `auto-lod` capability names it (`hybrid-1`). Its caches
/// are keyed with [`AutoLodAlgo::tag`] and carry [`AutoLodAlgo::marker`] in the file name (`pct25_lodh1_<hash>.lz4`),
/// so a stock cache and a hybrid one are never taken for each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoLodAlgo {
    name: String,
    /// Sources with fewer faces than this get the stock decimator from Dragon too (its `gate_faces`); 0: every auto
    /// LOD is this algorithm's.
    pub gate_faces: u32,
}

impl AutoLodAlgo {
    /// `None` for a name that could escape a path or isn't printable ASCII (blank, a space or control, `\ / : * ? " < > |`).
    pub fn new(name: &str) -> Option<Self> {
        let bad = |c: char| c as u32 > 0x7e || c <= ' ' || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        if name.trim().is_empty() || name.chars().any(bad) {
            return None;
        }
        Some(AutoLodAlgo { name: name.to_string(), gate_faces: 0 })
    }

    /// `hybrid-1`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Chained into the xmesh key: `lodalt-hybrid-1`.
    pub fn tag(&self) -> String {
        format!("lodalt-{}", self.name)
    }

    /// In the cache file name: `lodh1` for `hybrid-1` (first letter and version), else `lod-<name>`.
    pub fn marker(&self) -> String {
        let n = &self.name;
        match n.rfind('-') {
            Some(dash) if dash > 0 && dash < n.len() - 1 && n[dash + 1..].bytes().all(|b| b.is_ascii_digit()) => {
                let first = n.chars().next().map(|c| c.to_ascii_lowercase()).unwrap_or('x');
                format!("lod{first}{}", &n[dash + 1..])
            }
            _ => format!("lod-{}", n.to_ascii_lowercase()),
        }
    }
}

/// The GDT xmodel values in the xmesh key (C# `XModelLodParameters`, AP-DATA-51).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XModelLodParameters {
    pub position_priority: f32,
    pub normal_priority: f32,
    pub uv_priority: f32,
    pub color_priority: f32,
    pub scale: f32,
}

impl Default for XModelLodParameters {
    /// APE's values when `customAutogenParams` is 0: 32, 1/32, 1/16, 1/32, scale 1.
    fn default() -> Self {
        XModelLodParameters {
            position_priority: 32.0,
            normal_priority: 0.031_25,
            uv_priority: 0.0625,
            color_priority: 0.031_25,
            scale: 1.0,
        }
    }
}

impl XModelLodParameters {
    /// From GDT xmodel fields. `scale` is always read (default 1). With `customAutogenParams` 0 or missing the
    /// priorities are [`Default`]'s whatever the fields say; otherwise a missing one takes xmodel.gdf's default
    /// (12, 1.54, 3.5, 0.008). Keys match case-insensitively and the first one that parses wins.
    pub fn from_gdt<K: AsRef<str>, V: AsRef<str>>(fields: &[(K, V)]) -> Self {
        let read = |key: &str, fallback: f32| -> f32 {
            fields
                .iter()
                .filter(|(k, _)| k.as_ref().eq_ignore_ascii_case(key))
                .find_map(|(_, v)| parse_invariant_f32(v.as_ref()))
                .unwrap_or(fallback)
        };
        let d = Self::default();
        let scale = read("scale", d.scale);
        if read("customAutogenParams", 0.0) == 0.0 {
            return XModelLodParameters { scale, ..d };
        }
        XModelLodParameters {
            position_priority: read("lodPositionPriority", 12.0),
            normal_priority: read("lodNormalPriority", 1.54),
            uv_priority: read("LodUvPriority", 3.5),
            color_priority: read("LodColorPriority", 0.008),
            scale,
        }
    }
}

/// `float.TryParse(s, NumberStyles.Float, InvariantCulture)`: surrounding whitespace, a sign, digits with an optional
/// point and exponent, or the named infinities and NaN.
pub(crate) fn parse_invariant_f32(s: &str) -> Option<f32> {
    invariant_number(s).and_then(|t| t.parse::<f32>().ok())
}

/// `double.TryParse(s, NumberStyles.Float, InvariantCulture)`, as [`parse_invariant_f32`].
pub(crate) fn parse_invariant_f64(s: &str) -> Option<f64> {
    invariant_number(s).and_then(|t| t.parse::<f64>().ok())
}

/// The trimmed text when it is shaped like an invariant float, in a form Rust's parser reads.
fn invariant_number(s: &str) -> Option<&str> {
    let t = s.trim();
    match t.to_ascii_lowercase().as_str() {
        "infinity" | "+infinity" | "∞" => return Some("inf"),
        "-infinity" | "-∞" => return Some("-inf"),
        "nan" => return Some("NaN"),
        _ => {}
    }
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_51_lod_parameters_from_gdt() {
        let none: [(&str, &str); 0] = [];
        assert_eq!(XModelLodParameters::from_gdt(&none), XModelLodParameters::default());
        let ignored = [("lodPositionPriority", "5"), ("SCALE", " 2.5 ")];
        let p = XModelLodParameters::from_gdt(&ignored);
        assert_eq!((p.position_priority, p.scale), (32.0, 2.5));
        let custom = [("customAutogenParams", "1"), ("lodpositionpriority", "x"), ("lodPositionPriority", "7")];
        let p = XModelLodParameters::from_gdt(&custom);
        assert_eq!((p.position_priority, p.normal_priority, p.uv_priority, p.color_priority), (7.0, 1.54, 3.5, 0.008));
    }

    #[test]
    fn ap_data_50_auto_lod_marker_and_names() {
        let h = AutoLodAlgo::new("hybrid-1").map(|a| (a.tag(), a.marker()));
        assert_eq!(h, Some(("lodalt-hybrid-1".into(), "lodh1".into())));
        assert_eq!(AutoLodAlgo::new("Quad").map(|a| a.marker()), Some("lod-quad".into()));
        assert_eq!(AutoLodAlgo::new("x-").map(|a| a.marker()), Some("lod-x-".into()));
        for bad in ["", " ", "a/b", "..\\x", "a b", "é", "a:b"] {
            assert!(AutoLodAlgo::new(bad).is_none(), "{bad}");
        }
    }
}
