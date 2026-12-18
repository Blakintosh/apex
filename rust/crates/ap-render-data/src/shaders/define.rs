//! A shader variant's defines and stages (C# `ShaderDefine`, `ShaderStage`). A define list is ordered: the order is
//! part of the cache key, so two lists with the same defines in another order name different variants.

use std::fmt;

/// One preprocessor define of a shader variant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShaderDefine {
    pub name: String,
    pub value: String,
}

impl ShaderDefine {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        ShaderDefine { name: name.into(), value: value.into() }
    }

    /// A techsetdef or APE define string: `NAME` (value `1`) or `NAME VALUE`, split at the first space or tab. The
    /// text is trimmed first and the value after the split.
    pub fn parse(text: &str) -> Self {
        let s = text.trim();
        match s.find([' ', '\t']) {
            None => ShaderDefine::new(s, "1"),
            Some(sp) => ShaderDefine::new(&s[..sp], s[sp + 1..].trim()),
        }
    }

    /// Parses a list of define strings, skipping blank ones.
    pub fn parse_list<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<ShaderDefine> {
        texts.into_iter().filter(|t| !t.trim().is_empty()).map(ShaderDefine::parse).collect()
    }
}

impl fmt::Display for ShaderDefine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.name, self.value)
    }
}

/// The pipeline stage of a cached shader. The numbers follow APE's stage enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShaderStage {
    Vertex = 0,
    Geometry = 1,
    Hull = 2,
    Domain = 3,
    Pixel = 4,
    Compute = 5,
}

impl ShaderStage {
    /// Every stage, in APE's order.
    pub const ALL: [ShaderStage; 6] = [
        ShaderStage::Vertex,
        ShaderStage::Geometry,
        ShaderStage::Hull,
        ShaderStage::Domain,
        ShaderStage::Pixel,
        ShaderStage::Compute,
    ];

    /// The shader model 5 profile (`vs_5_0`, `ps_5_0`, ...; APE `off_140B01700`).
    pub fn target(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "vs_5_0",
            ShaderStage::Geometry => "gs_5_0",
            ShaderStage::Hull => "hs_5_0",
            ShaderStage::Domain => "ds_5_0",
            ShaderStage::Pixel => "ps_5_0",
            ShaderStage::Compute => "cs_5_0",
        }
    }

    /// The default entry point (`vs_main`, `gs_main`, ...). A tessellated techsetdef vertex shader (`ls = ...`) uses
    /// `ls_main` instead.
    pub fn default_entry(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "vs_main",
            ShaderStage::Geometry => "gs_main",
            ShaderStage::Hull => "hs_main",
            ShaderStage::Domain => "ds_main",
            ShaderStage::Pixel => "ps_main",
            ShaderStage::Compute => "cs_main",
        }
    }

    /// The two-letter techsetdef key (`vs`, `ps`, ...).
    pub fn key(self) -> &'static str {
        &self.default_entry()[..2]
    }
}
