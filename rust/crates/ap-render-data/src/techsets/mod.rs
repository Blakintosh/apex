//! Techsets (C# `Apex.Render.Data.Techsets`): the ToolsGfx techsetdefs that say how a material draws, and the binding
//! of a material to shader variants.
//!
//! How a material gets to the GPU:
//!
//! 1. [`TechsetdefLibrary::load`] instantiates the techsetdef a material's GDT `materialType` names for a
//!    [`MaterialType`] (the prefix: `mc/` for a skinned model, ...): its [`Techset`] has techniques (one per ToolsGfx
//!    slot it fills, each with stages naming shader variants and a compiled [`StateDescription`]) and material
//!    elements (textures, samplers, constants) bound to GDT fields.
//! 2. [`evaluate_material`] evaluates the elements against the material's GDT fields over the deffile defaults:
//!    image names, sampler states and constant values.
//! 3. [`bind_technique`] loads each stage's DXBC from the [`ShaderCache`](crate::shaders::ShaderCache) and binds by
//!    reflected name: `$Globals` bytes at b0, textures t0.., samplers s0...
//!
//! The material editor's side (categories, types and tweaks) is here too, and `ap-gdf`'s techsetdef trait is
//! implemented over it.

mod binder;
mod elements;
mod evaluator;
mod expression;
mod gdf;
mod library;
mod preprocess;
mod refs;
mod samplers;
mod states;
mod syntax;
mod techset;
mod tweaks;
mod types;
mod unit;

pub use binder::{
    FIRST_CODE_SAMPLER_SLOT, FIRST_CODE_SRV_SLOT, GLOBALS_NAME, SamplerSlot, StageBinding, TextureSlot, bind_stage,
    bind_technique, build_constant_buffer,
};
pub use elements::{
    ConstantElement, ElementBody, GdtBinding, ImageClass, MaterialElement, MaterialElementKind, SamplerElement,
    TextureElement,
};
pub use evaluator::{
    EvaluatedConstant, EvaluatedMaterial, EvaluatedSampler, EvaluatedTexture, MaterialFields, TextureMetrics,
    evaluate_material,
};
pub use expression::{ExpressionError, ExpressionScope, evaluate as evaluate_expression, srgb_to_linear};
pub use library::TechsetdefLibrary;
pub use samplers::{SamplerDescription, TextureAddressMode, TextureFilter, filter_bits, sampler_from_bits, tile_bits};
pub use states::{
    BlendDescription, BlendFactor, BlendOperation, ColorWriteMask, ComparisonFunction, CullMode, DepthStencilDescription,
    FillMode, PolygonOffset, RasterizerDescription, RenderTargetBlend, StateDescription, StencilFaceDescription,
    StencilOperation, depth_bias,
};
pub use techset::{TechniqueDefinition, TechniqueStage, Techset, TechsetGlobals};
pub use types::{MaterialRenderFlags, MaterialType, RENDER_FLAG_NAMES, ToolsGfxTechnique, toolsgfx_define};

pub use ap_gdf::techset::{TechsetdefTweak, TweakRange};

use std::path::Path;

/// Why a techsetdef couldn't be loaded.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TechsetError {
    /// No techsetdef of that name, or no techsetdef root.
    #[error("{0}")]
    NotFound(String),
    /// A file couldn't be read (one mid-save, say).
    #[error("{path}: {message}")]
    Io { path: String, message: String },
}

impl TechsetError {
    pub(crate) fn io(path: &Path, e: &std::io::Error) -> Self {
        TechsetError::Io { path: path.display().to_string(), message: e.to_string() }
    }
}

/// `Path.GetFileName`.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `Path.GetFileNameWithoutExtension`.
pub(crate) fn file_stem(path: &Path) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(i) => name[..i].to_owned(),
        None => name,
    }
}
