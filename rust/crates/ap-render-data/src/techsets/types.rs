//! The fixed tables a techset is instantiated against (C# `MaterialType`, `ToolsGfxTechnique`, `MaterialRenderFlags`):
//! material type prefixes and their defines, the technique slots ToolsGfx draws, and the RenderFlags bits.

use ap_gdf::ci::eq_ignore_case;

use crate::shaders::ShaderDefine;

/// A ToolsGfx material type (APE `techsetdef_mtl_types.cpp`, table 0x14087A3C0). It picks the define prefix a techset
/// is instantiated with; the defines are both techsetdef preprocessor defines and part of every shader define list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MaterialType {
    /// No prefix, no defines.
    None,
    /// `mc/`: a GPU-skinned model.
    Model,
    /// `mcs/`: a model with siege skinning.
    ModelSiege,
    /// `wc/`: world geometry with vertex colour.
    World,
    /// `vd/`: a volume decal.
    VolumeDecal,
    /// `vdd/`: a dynamic volume decal.
    DynamicVolumeDecal,
    /// `ei/`: the instanced effect vertex format.
    EffectInstanced,
    /// `el/`: the legacy effect vertex format.
    EffectLegacy,
    /// `ec/`: the cloud effect vertex format.
    EffectCloud,
}

/// The ToolsGfx global techsetdef define (APE `Techset_InitGlobals` 0x140466B80).
pub fn toolsgfx_define() -> ShaderDefine {
    ShaderDefine::new("TOOLSGFX", "1")
}

impl MaterialType {
    pub const ALL: [MaterialType; 9] = [
        MaterialType::None,
        MaterialType::Model,
        MaterialType::ModelSiege,
        MaterialType::World,
        MaterialType::VolumeDecal,
        MaterialType::DynamicVolumeDecal,
        MaterialType::EffectInstanced,
        MaterialType::EffectLegacy,
        MaterialType::EffectCloud,
    ];

    /// The prefix as `availablePrefixes` writes it (`mc/`, ...; empty for `None`).
    pub fn prefix(self) -> &'static str {
        match self {
            MaterialType::None => "",
            MaterialType::Model => "mc/",
            MaterialType::ModelSiege => "mcs/",
            MaterialType::World => "wc/",
            MaterialType::VolumeDecal => "vd/",
            MaterialType::DynamicVolumeDecal => "vdd/",
            MaterialType::EffectInstanced => "ei/",
            MaterialType::EffectLegacy => "el/",
            MaterialType::EffectCloud => "ec/",
        }
    }

    /// Parses a prefix (`mc/`, `mc`, or empty for `None`), ignoring case; `None` (the option) when unknown.
    pub fn from_prefix(prefix: &str) -> Option<MaterialType> {
        let p = format!("{}/", prefix.trim().trim_end_matches('/'));
        if p == "/" {
            return Some(MaterialType::None);
        }
        MaterialType::ALL.into_iter().find(|t| eq_ignore_case(t.prefix(), &p))
    }

    /// The defines that follow `TOOLSGFX 1` for this type, in APE's order.
    pub fn defines(self) -> Vec<ShaderDefine> {
        let d = |pairs: &[(&str, &str)]| pairs.iter().map(|(n, v)| ShaderDefine::new(*n, *v)).collect();
        match self {
            MaterialType::None => Vec::new(),
            MaterialType::Model => d(&[("USE_GPU_SKIN", "1"), ("USE_SIEGE_SKINNING", "0")]),
            MaterialType::ModelSiege => d(&[("USE_GPU_SKIN", "1"), ("USE_SIEGE_SKINNING", "1")]),
            MaterialType::World => d(&[
                ("RECEIVE_ONLY_STATIC_FORWARD_DECALS", "1"),
                ("USE_GPU_SKIN", "0"),
                ("USE_SIEGE_SKINNING", "0"),
                ("USE_VERTEX_COLOR", "1"),
            ]),
            MaterialType::VolumeDecal => {
                d(&[("MTL_TYPE_VOL_DECAL", "1"), ("MTL_TYPE_DYN_VOL_DECAL", "0"), ("USE_VERTEX_COLOR", "1")])
            }
            MaterialType::DynamicVolumeDecal => {
                d(&[("MTL_TYPE_VOL_DECAL", "1"), ("MTL_TYPE_DYN_VOL_DECAL", "1"), ("USE_VERTEX_COLOR", "1")])
            }
            MaterialType::EffectInstanced => d(&[("EFFECT_INSTANCED_VERTEX_FORMAT", "1")]),
            MaterialType::EffectLegacy => d(&[("EFFECT_LEGACY_VERTEX_FORMAT", "1")]),
            MaterialType::EffectCloud => d(&[("EFFECT_CLOUD_VERTEX_FORMAT", "1")]),
        }
    }
}

/// The ToolsGfx technique slots (`Techset_InitTechniqueNames` 0x1407E8CE0). APE looks up a `Technique` with exactly the
/// slot's name; other techniques are never drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ToolsGfxTechnique {
    DepthPrepass,
    Gbuffer,
    Lit,
    Oit,
    Unlit,
    BuildShadowmapDepth,
    BuildShadowmapDepthLayered,
    Wireframe,
    Browser,
    DebugColorTexel,
    TriDensity,
}

const TECHNIQUE_NAMES: [(ToolsGfxTechnique, &str); 11] = [
    (ToolsGfxTechnique::DepthPrepass, "depth prepass"),
    (ToolsGfxTechnique::Gbuffer, "gbuffer"),
    (ToolsGfxTechnique::Lit, "lit"),
    (ToolsGfxTechnique::Oit, "oit"),
    (ToolsGfxTechnique::Unlit, "unlit"),
    (ToolsGfxTechnique::BuildShadowmapDepth, "build shadowmap depth"),
    (ToolsGfxTechnique::BuildShadowmapDepthLayered, "build shadowmap depth layered"),
    (ToolsGfxTechnique::Wireframe, "wireframe"),
    (ToolsGfxTechnique::Browser, "browser"),
    (ToolsGfxTechnique::DebugColorTexel, "debug color texel"),
    (ToolsGfxTechnique::TriDensity, "tri density"),
];

impl ToolsGfxTechnique {
    /// The techsetdef technique name of the slot (`"gbuffer"`).
    pub fn name(self) -> &'static str {
        TECHNIQUE_NAMES[self as usize].1
    }

    /// The slot a technique name fills (exact, case-sensitive), or `None` for techniques ToolsGfx never draws.
    pub fn from_name(name: &str) -> Option<ToolsGfxTechnique> {
        TECHNIQUE_NAMES.iter().find(|(_, n)| *n == name).map(|(t, _)| *t)
    }
}

/// RenderFlags bits (materials.md §2.2). The named combinations live in `renderFlags.techsetdef`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MaterialRenderFlags(pub u32);

/// The flag names a RenderFlags block's keys use, and their bits.
pub const RENDER_FLAG_NAMES: [(&str, u32); 31] = [
    ("Is2D", 0x1),
    ("IsGbuffer", 0x2),
    ("IsOpaque", 0x4),
    ("IsDecal", 0x8),
    ("IsDoubleSided", 0x10),
    ("IsTransparent", 0x20),
    ("IsEmissive", 0x40),
    ("IsSky", 0x80),
    ("CastsShadows", 0x100),
    ("RequiresPrepass", 0x200),
    ("ShouldSortIndices", 0x400),
    ("NeedOpaqueResolve", 0x800),
    ("NeedOpaqueDepthResolve", 0x1000),
    ("NeedCurrentResolve", 0x2000),
    ("NeedCurrentDepthResolve", 0x4000),
    ("ForFX", 0x8000),
    ("EmissiveFX", 0x10000),
    ("IsOccluder", 0x20000),
    ("IsAnimating", 0x40000),
    ("PlatformOrbis", 0x80000),
    ("PlatformPC", 0x100000),
    ("PlatformDurango", 0x200000),
    ("GlassShard", 0x400000),
    ("IsVolDecal", 0x800000),
    ("UseRevealMap", 0x1000000),
    ("IsSubSurfaceScattering", 0x2000000),
    ("PostBlur", 0x4000000),
    ("NoBspCollision", 0x8000000),
    ("NoDuplicate", 0x10000000),
    ("IsWater", 0x20000000),
    ("IsPaintshop", 0x40000000),
];

impl MaterialRenderFlags {
    pub const IS_DECAL: u32 = 0x8;
    pub const IS_GBUFFER: u32 = 0x2;
    pub const IS_TRANSPARENT: u32 = 0x20;

    pub fn contains(self, bits: u32) -> bool {
        self.0 & bits == bits
    }

    /// A flag key's bits as .NET's `Enum.TryParse(key, ignoreCase: true)` reads it: a flag name in any case, `None`,
    /// or a plain number.
    pub fn parse_flag(key: &str) -> Option<u32> {
        let k = key.trim();
        if eq_ignore_case(k, "None") {
            return Some(0);
        }
        if let Some((_, bit)) = RENDER_FLAG_NAMES.iter().find(|(n, _)| eq_ignore_case(n, k)) {
            return Some(*bit);
        }
        let digits = k.strip_prefix('+').unwrap_or(k);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return digits.parse().ok();
        }
        None
    }
}
