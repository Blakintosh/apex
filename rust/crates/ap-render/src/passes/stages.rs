//! The scene stages' captured fixed-function states (C# `GBufferPass`, `ForwardPass`, `SssPass`, `SunShadowPass`).

use super::draw::StageState;
use crate::states::*;

/// RENDER_STAGE_LIT_DEFERRED_OPAQUE: depth GREATER_EQUAL with write, stencil 255 stamped where geometry is, MRT ×3.
pub fn gbuffer() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(true, Compare::LessEqual, Compare::Always, StencilOp::Replace),
        stencil_ref: 255,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 3,
    }
}

/// RENDER_STAGE_EMISSIVE_SKY: only where the G-buffer left stencil ≠ 255, depth GREATER_EQUAL without write.
pub fn sky() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(false, Compare::LessEqual, Compare::NotEqual, StencilOp::Keep),
        stencil_ref: 255,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 1,
    }
}

/// Emissive and lit-forward opaque: depth GREATER_EQUAL with write, no stencil.
pub fn opaque() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(true, Compare::LessEqual, Compare::Disable, StencilOp::Disable),
        stencil_ref: 0,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 1,
    }
}

/// RENDER_STAGE_TRANSPARENT through OIT: RT29 gets the fallback accumulation (colour DestAlpha·src + dst, alpha
/// 0·src + (1 − srcA)·dst); depth GREATER_EQUAL without write.
pub fn transparent() -> StageState {
    StageState {
        blend: blend(WRITE_RGBA, BlendFactor::DestAlpha, BlendFactor::One, BlendFactor::Zero, BlendFactor::InvSrcAlpha),
        depth_stencil: depth_stencil(false, Compare::LessEqual, Compare::Disable, StencilOp::Disable),
        stencil_ref: 0,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 1,
    }
}

/// The prepass lists (SSS and lit-forward "depth prepass"): depth GREATER with write.
pub fn prepass() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(true, Compare::Less, Compare::Disable, StencilOp::Disable),
        stencil_ref: 0,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 1,
    }
}

/// The SSS "lit" draws: MRT ×3, stencil 255 stamped, depth GREATER_EQUAL without write.
pub fn sss_lit() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(false, Compare::LessEqual, Compare::Always, StencilOp::Replace),
        stencil_ref: 255,
        raster: RasterBits::cull(Cull::Back),
        render_targets: 3,
    }
}

/// The sun cascades: depth GREATER + write, cull back, depth clip off, shadow-map bias.
pub fn sun_shadow() -> StageState {
    StageState {
        blend: BLEND_REPLACE,
        depth_stencil: depth_stencil(true, Compare::Less, Compare::Disable, StencilOp::Disable),
        stencil_ref: 0,
        raster: RasterBits::SUN_SHADOW,
        render_targets: 1,
    }
}

/// skin_hblur: One/Zero with blending on (word 152736 | RGBA).
pub fn sss_hblur_blend() -> u32 {
    blend(WRITE_RGBA, BlendFactor::One, BlendFactor::Zero, BlendFactor::One, BlendFactor::Zero)
}

/// skin_vblur: additive One/One (word 169248 | RGBA).
pub fn sss_vblur_blend() -> u32 {
    blend(WRITE_RGBA, BlendFactor::One, BlendFactor::One, BlendFactor::One, BlendFactor::One)
}

/// The blurs' depth-stencil word 160: depth off, stencil EQUAL (ref 255), keep.
pub const SSS_BLUR_DEPTH_STENCIL: u32 = depth_stencil(false, Compare::Disable, Compare::Equal, StencilOp::Keep);
