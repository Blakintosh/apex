//! An image asset's conversion settings and the settings folder they name (C# `ImageConversionSettings`; APE
//! `ToolsGfx_Image_LoadFromGdt` 0x1403EF8C0 and the folder built in `ToolsGfx_Image_LoadOrConvert` 0x1403ED1F0;
//! AP-DATA-74, AP-DATA-75).

use crate::io::{DataError, DataResult};

/// ToolsGfx image type (`gImageTypeNames`); APE implements Texture and Cube only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageType {
    Texture,
    TextureArray,
    Cube,
    CubeArray,
    Volume,
}

/// The conversion semantic (the class token of the settings folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Semantic {
    Color,
    HdrColor,
    Normal,
    Scalar,
    DualScalar,
    QuadScalar,
    Lut,
}

/// Compression: 1 compressed, 2 compressed high color, 3 compressed low color, 4 compressed no alpha, 5 uncompressed
/// (also "shared exponent").
pub const UNCOMPRESSED: u32 = 5;
/// `mipMode` 6: no mips (`noMipMaps`).
pub const MIP_NONE: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageConversionSettings {
    pub image_type: ImageType,
    pub semantic: Semantic,
    /// 1..=5, see [`UNCOMPRESSED`].
    pub compression: u32,
    pub clamp_u: bool,
    pub clamp_v: bool,
    /// 0 Average, 1 Luminance, 2 Alpha, 3 Luminance Alpha, 4 Max, 5 PunchThru, 6 none ([`MIP_NONE`]).
    pub mip_mode: u32,
    /// Levels dropped from the top (`1/1` = 0 .. `1/8` = 3).
    pub mip_base: u32,
    /// `glossVarianceScale` clamped to [0, 1] (normal maps; 1 otherwise).
    pub gloss_variance_scale: f32,
    pub premultiplied_alpha: bool,
}

impl Default for ImageConversionSettings {
    fn default() -> Self {
        ImageConversionSettings {
            image_type: ImageType::Texture,
            semantic: Semantic::Color,
            compression: 1,
            clamp_u: false,
            clamp_v: false,
            mip_mode: 0,
            mip_base: 0,
            gloss_variance_scale: 1.0,
            premultiplied_alpha: false,
        }
    }
}

const TYPE_NAMES: [&str; 5] = ["Texture", "TextureArray", "Cube", "CubeArray", "Volume"];
const SEMANTIC_NAMES: [&str; 7] = ["color", "hdrcolor", "normal", "scalar", "dualscalar", "quadscalar", "lut"];
const MIP_SUFFIXES: [&str; 7] = ["_mipAvg", "_mipLum", "_mipAlpha", "_mipLumAlpha", "_mipMax", "_mipPunchThru", "_mipNone"];
const ALL_TYPES: [ImageType; 5] = [ImageType::Texture, ImageType::TextureArray, ImageType::Cube, ImageType::CubeArray, ImageType::Volume];
const ALL_SEMANTICS: [Semantic; 7] =
    [Semantic::Color, Semantic::HdrColor, Semantic::Normal, Semantic::Scalar, Semantic::DualScalar, Semantic::QuadScalar, Semantic::Lut];

/// GDT `semantic` → conversion semantic (`Techset_InitImageSemanticNames` 0x1407E53D0). Names not here (camoMap,
/// Emblem, emissiveMap, …) APE rejects: "Unknown image semantic".
pub fn semantic_of(gdt_semantic: &str) -> Option<Semantic> {
    Some(match gdt_semantic {
        "2d" | "colorMap" | "diffuseMap" | "effectMap" | "specularMap" => Semantic::Color,
        "HDR" | "Eye Caustic" | "Custom" => Semantic::HdrColor,
        "specularMask" | "glossMap" | "occlusionMap" | "revealMap" | "thicknessMap" | "One Channel" => Semantic::Scalar,
        "multipleMask" => Semantic::QuadScalar,
        "normalMap" => Semantic::Normal,
        "LutTpage" => Semantic::Lut,
        "Two Channel" => Semantic::DualScalar,
        _ => return None,
    })
}

impl ImageConversionSettings {
    /// `Type_semantic[_uncomp|_lowColor|_noAlpha][_clampUV|_clampU|_clampV]_mipX[_mipBaseN][_varN][_premul]`
    /// (asset_caches.md §6.1), e.g. `Texture_normal_mipAvg_var100`.
    pub fn settings_directory(&self) -> String {
        let mut s = format!("{}_{}", TYPE_NAMES[self.image_type as usize], SEMANTIC_NAMES[self.semantic as usize]);
        if self.compression == UNCOMPRESSED {
            s.push_str("_uncomp");
        } else if self.semantic == Semantic::Color && self.compression == 3 {
            s.push_str("_lowColor");
        } else if self.semantic == Semantic::Color && self.compression == 4 {
            s.push_str("_noAlpha");
        }
        let cube = self.image_type == ImageType::Cube;
        match (self.clamp_u && !cube, self.clamp_v && !cube) {
            (true, true) => s.push_str("_clampUV"),
            (true, false) => s.push_str("_clampU"),
            (false, true) => s.push_str("_clampV"),
            _ => {}
        }
        s.push_str(MIP_SUFFIXES.get(self.mip_mode as usize).copied().unwrap_or("_mipAvg"));
        if self.mip_base != 0 {
            s.push_str(&format!("_mipBase{}", self.mip_base));
        }
        if self.semantic == Semantic::Normal {
            s.push_str(&format!("_var{}", (self.gloss_variance_scale * 100.0 + 0.5) as i32));
        }
        if self.premultiplied_alpha {
            s.push_str("_premul");
        }
        s
    }

    /// The settings a folder name stands for ([`settings_directory`](Self::settings_directory) read back). The
    /// compression of a compressed image isn't in the name except low colour and no alpha, so this gives 1 (which
    /// converts the same way). `None` for a name that isn't one.
    pub fn parse_settings_directory(dir: &str) -> Option<Self> {
        let (ty, rest) = dir.split_once('_')?;
        let image_type = ALL_TYPES[TYPE_NAMES.iter().position(|t| *t == ty)?];
        let mut parts = rest.split('_');
        let sem = parts.next()?;
        let semantic = ALL_SEMANTICS[SEMANTIC_NAMES.iter().position(|t| *t == sem)?];
        let mut s = ImageConversionSettings { image_type, semantic, ..Self::default() };
        let mut seen_mip = false;
        for p in parts {
            match p {
                "uncomp" => s.compression = UNCOMPRESSED,
                "lowColor" => s.compression = 3,
                "noAlpha" => s.compression = 4,
                "clampUV" => (s.clamp_u, s.clamp_v) = (true, true),
                "clampU" => s.clamp_u = true,
                "clampV" => s.clamp_v = true,
                "premul" => s.premultiplied_alpha = true,
                _ if p.starts_with("mipBase") => s.mip_base = p["mipBase".len()..].parse().ok()?,
                _ if p.starts_with("var") => s.gloss_variance_scale = p["var".len()..].parse::<f32>().ok()? / 100.0,
                _ if p.starts_with("mip") => {
                    s.mip_mode = MIP_SUFFIXES.iter().position(|m| m[1..] == *p)? as u32;
                    seen_mip = true;
                }
                _ => return None,
            }
        }
        if s.semantic == Semantic::Lut {
            s.compression = UNCOMPRESSED;
        }
        (seen_mip && s.settings_directory() == dir).then_some(s)
    }

    /// The settings of a GDT `image.gdf` entry (0x1403EF8C0). Missing fields take image.awi's defaults (the first
    /// combo entry, checkboxes off, `glossVarianceScale` 1). Keys match exactly.
    ///
    /// # Errors
    /// [`DataError::Unsupported`] for what APE refuses: unknown semantic, compression or mip names, and image types
    /// other than Texture and Cube.
    pub fn from_gdt<K: AsRef<str>, V: AsRef<str>>(fields: &[(K, V)]) -> DataResult<Self> {
        let lookup = |k: &str| fields.iter().find(|(key, _)| key.as_ref() == k).map(|(_, v)| v.as_ref());
        let get = |k: &str, d: &'static str| lookup(k).unwrap_or(d).to_string();
        let flag = |k: &str| {
            lookup(k).map(str::trim).is_some_and(|t| {
                !t.is_empty() && t != "0" && !crate::hashing::parse_invariant_f64(t).is_some_and(|d| d == 0.0)
            })
        };
        let unsupported = |m: String| DataError::Unsupported(m);

        let type_name = get("imageType", "Texture");
        let image_type = match type_name.as_str() {
            "Texture" => ImageType::Texture,
            "Cube" => ImageType::Cube,
            "TextureArray" | "CubeArray" | "Volume" => return Err(unsupported(format!("Image type '{type_name}' not implemented"))),
            _ => return Err(unsupported(format!("Unknown image type '{type_name}'"))),
        };
        let sem_name = get("semantic", "2d");
        let semantic = semantic_of(&sem_name).ok_or_else(|| unsupported(format!("Unknown image semantic '{sem_name}'")))?;
        let default_comp =
            if semantic == Semantic::Color && matches!(sem_name.as_str(), "diffuseMap" | "effectMap") { "compressed high color" } else { "compressed" };
        let comp_name = get("compressionMethod", default_comp);
        let mut compression = match comp_name.as_str() {
            "compressed" => 1,
            "compressed high color" => 2,
            "compressed low color" => 3,
            "compressed no alpha" => 4,
            "shared exponent" | "uncompressed" => UNCOMPRESSED,
            _ => return Err(unsupported(format!("Unknown image compression method '{comp_name}'"))),
        };
        let mut mip_mode = MIP_NONE;
        if !flag("noMipMaps") {
            let mm = get("mipMode", "Average");
            mip_mode = match mm.as_str() {
                "Average" => 0,
                "Luminance" => 1,
                "Alpha" => 2,
                "Luminance Alpha" => 3,
                "Max" => 4,
                "PunchThru" => 5,
                _ => return Err(unsupported(format!("Unknown image mipmap method '{mm}'"))),
            };
        }
        let mb = get("mipBase", "1/1");
        let mip_base = match mb.as_str() {
            "1/1" => 0,
            "1/2" => 1,
            "1/4" => 2,
            "1/8" => 3,
            _ => return Err(unsupported(format!("Unknown image mipBase '{mb}'"))),
        };
        let (mut clamp_u, mut clamp_v) = (flag("clampU"), flag("clampV"));
        if image_type == ImageType::Cube {
            (clamp_u, clamp_v) = (false, false);
        }
        let mut var = 1.0f32;
        if semantic == Semantic::Lut {
            compression = UNCOMPRESSED;
            mip_mode = MIP_NONE;
            (clamp_u, clamp_v) = (true, true);
        } else if semantic == Semantic::Normal {
            var = lookup("glossVarianceScale").and_then(crate::hashing::parse_invariant_f32).unwrap_or(1.0);
            var = var.clamp(0.0, 1.0);
        }
        Ok(ImageConversionSettings {
            image_type,
            semantic,
            compression,
            clamp_u,
            clamp_v,
            mip_mode,
            mip_base,
            gloss_variance_scale: var,
            premultiplied_alpha: flag("premulAlpha"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_74_settings_directory_names() {
        let n = ImageConversionSettings { semantic: Semantic::Normal, ..Default::default() };
        assert_eq!(n.settings_directory(), "Texture_normal_mipAvg_var100");
        let c = ImageConversionSettings {
            image_type: ImageType::Cube,
            semantic: Semantic::HdrColor,
            clamp_u: true,
            mip_mode: MIP_NONE,
            ..Default::default()
        };
        assert_eq!(c.settings_directory(), "Cube_hdrcolor_mipNone");
        let l = ImageConversionSettings { compression: 3, clamp_u: true, clamp_v: true, mip_base: 2, premultiplied_alpha: true, ..Default::default() };
        assert_eq!(l.settings_directory(), "Texture_color_lowColor_clampUV_mipAvg_mipBase2_premul");
        // _lowColor and _noAlpha are colour-only.
        let s = ImageConversionSettings { semantic: Semantic::Scalar, compression: 4, ..Default::default() };
        assert_eq!(s.settings_directory(), "Texture_scalar_mipAvg");
        for dir in ["Texture_normal_mipAvg_mipBase1_var25", "Texture_color_uncomp_clampUV_mipNone_premul", "Cube_hdrcolor_mipNone", "Texture_lut_uncomp_clampUV_mipNone"] {
            assert_eq!(ImageConversionSettings::parse_settings_directory(dir).map(|s| s.settings_directory()).as_deref(), Some(dir));
        }
        assert!(ImageConversionSettings::parse_settings_directory("Texture_color").is_none());
    }

    #[test]
    fn ap_data_75_settings_from_gdt() -> DataResult<()> {
        let none: [(&str, &str); 0] = [];
        assert_eq!(ImageConversionSettings::from_gdt(&none)?, ImageConversionSettings::default());
        let d = ImageConversionSettings::from_gdt(&[("semantic", "diffuseMap"), ("noMipMaps", "1"), ("mipBase", "1/4")])?;
        assert_eq!((d.compression, d.mip_mode, d.mip_base), (2, MIP_NONE, 2));
        let lut = ImageConversionSettings::from_gdt(&[("semantic", "LutTpage")])?;
        assert_eq!(lut.settings_directory(), "Texture_lut_uncomp_clampUV_mipNone");
        let nrm = ImageConversionSettings::from_gdt(&[("semantic", "normalMap"), ("glossVarianceScale", "1.7"), ("clampU", "0.0")])?;
        assert_eq!((nrm.gloss_variance_scale, nrm.clamp_u), (1.0, false));
        let cube = ImageConversionSettings::from_gdt(&[("imageType", "Cube"), ("clampU", "1")])?;
        assert!(!cube.clamp_u);
        assert!(matches!(ImageConversionSettings::from_gdt(&[("semantic", "camoMap")]), Err(DataError::Unsupported(_))));
        assert!(ImageConversionSettings::from_gdt(&[("imageType", "Volume")]).is_err());
        Ok(())
    }
}
