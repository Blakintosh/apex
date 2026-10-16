//! Engine built-in images referenced as techsetdef defaults (`$white_diffuse`, `$identitynormalmap`, ...), C#
//! `BuiltinImages`. They are not GDT assets; this table maps them to the stock source files under `texture_assets`
//! whose converted copies live in the image cache.
//!
//! The mapping is inferred (APE's own table was not found in the executable). Checked against the barrel capture:
//! `$specular` is an 8x8 BC7_SRGB 2-mip image (= `default_specular.tif` in `Texture_color_mipAvg`) and `$white_ao` an 8x8
//! BC4 2-mip image. `$env_brdf_generic` is exact (lighting_data.md 4).

use std::path::{Path, PathBuf};

use super::error::{PayloadReader, Result};
use super::image_cache::{CachedImage, ImageCache, ImageClass};

use ImageClass::{Color, DualScalar, HdrColor, Lut, Normal, QuadScalar, Scalar};

const MAP: [(&str, &str, ImageClass); 29] = [
    ("$white", r"t7_default\default_white_255.tif", Color),
    ("$white_diffuse", r"t7_default\default_white_255.tif", Color),
    ("$white_color", r"t7_default\default_white_255.tif", Color),
    ("$white_effect", r"t7_default\default_white_255.tif", Color),
    ("$white_diffuse_hdr", r"t7_default\default_white_255.tif", HdrColor),
    ("$black", r"t7_default\default_black_0.tif", Color),
    ("$black_diffuse", r"t7_default\default_black_0.tif", Color),
    ("$black_color", r"t7_default\default_black_0.tif", Color),
    ("$blacktransparent_color", r"t7_default\default_black_0_alpha_0.tif", Color),
    ("$gray_color", r"t7_default\default_gray_128.tif", Color),
    ("$gray_32_one_channel", r"t7_default\default_gray_32.tif", Scalar),
    ("$identitynormalmap", r"t7_default\default_normal.tif", Normal),
    ("$identitynormal", r"t7_default\default_normal.tif", Normal),
    ("$normal", r"t7_default\default_normal.tif", Normal),
    ("$specular", r"t7_default\default_specular.tif", Color),
    ("$white_specular", r"t7_default\default_white_255.tif", Scalar),
    ("$white_gloss", r"t7_default\default_gloss.tif", Scalar),
    ("$white_ao", r"t7_default\default_white_255.tif", Scalar),
    ("$white_reveal", r"t7_default\default_white_255.tif", Scalar),
    ("$half_reveal", r"t7_default\default_gray_128.tif", Scalar),
    ("$black_reveal", r"t7_default\default_black_0.tif", Scalar),
    ("$thickness", r"t7_default\default_thickness.tif", Scalar),
    ("$white_thickness", r"t7_default\default_white_255.tif", Scalar),
    ("$white_multimask", r"t7_default\default_white_255.tif", QuadScalar),
    ("$black_multimask", r"t7_default\default_black_0.tif", QuadScalar),
    ("$identityflowmap", r"t7_default\default_flowmap.tif", Color),
    ("$env_brdf_generic", r"code\env_brdf_generic.tif", DualScalar),
    ("$env_brdf_glass", r"code\env_brdf_glass.tif", DualScalar),
    ("$env_cone_lut", r"code\cone_lut.tif", Lut),
];

pub struct BuiltinImages;

impl BuiltinImages {
    /// All known built-in names.
    pub fn names() -> impl Iterator<Item = &'static str> {
        MAP.iter().map(|m| m.0)
    }

    /// The stock source file (absolute) and cache class a built-in maps to.
    pub fn try_resolve(texture_assets_dir: &Path, name: &str) -> Option<(PathBuf, ImageClass)> {
        let (_, file, class) = MAP.iter().find(|m| m.0.eq_ignore_ascii_case(name))?;
        Some((texture_assets_dir.join(file), *class))
    }

    /// Loads a built-in from the image cache. `preferred_class` (the texture element's class) wins over the table's
    /// class when a cached copy of that class exists. `None` when unknown or not cached.
    pub fn load(
        cache: &ImageCache,
        name: &str,
        preferred_class: Option<ImageClass>,
        reader: &dyn PayloadReader,
    ) -> Result<Option<CachedImage>> {
        let Some((src, class)) = Self::try_resolve(cache.texture_assets_dir(), name) else {
            return Ok(None);
        };
        let src = src.to_string_lossy().into_owned();
        let mut entry = None;
        if let Some(p) = preferred_class
            && let Some((e, _)) = cache.find(&src, Some(p), None, 0)
            && e.class_token().eq_ignore_ascii_case(p.cache_token())
        {
            entry = Some(e);
        }
        let entry = entry.or_else(|| cache.find(&src, Some(class), None, 0).map(|(e, _)| e));
        match entry {
            Some(e) => ImageCache::load_file(&e.path, reader).map(Some),
            None => Ok(None),
        }
    }
}
