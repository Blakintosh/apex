//! ToolsGfx state words and the D3D11 state objects they make (C# `GfxStateBits`, `StateFactory`, State.cpp).
//! ToolsGfx renders with reversed Z (depth cleared to 0): its "less" and "lessEqual" become GREATER and
//! GREATER_EQUAL, and comparison samplers use GREATER.

use std::cell::RefCell;
use std::collections::HashMap;

use anyhow::{Context as _, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Foundation::FALSE;

/// Blend factors of a blend word (`0x140AF0C60..`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum BlendFactor {
    None = 0,
    Zero = 1,
    One = 2,
    SrcColor = 3,
    SrcAlpha = 4,
    InvSrcAlpha = 5,
    InvSrc1Alpha = 6,
    DestAlpha = 7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Compare {
    Disable = 0,
    Always = 1,
    Equal = 2,
    NotEqual = 3,
    Less = 4,
    LessEqual = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum StencilOp {
    Disable = 0,
    Keep = 1,
    Zero = 2,
    Replace = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cull {
    None,
    Back,
    Front,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolygonOffset {
    None,
    StaticDecal,
    WeaponImpact,
    Shadowmap,
    Tools,
}

pub const WRITE_A: u32 = 8;
pub const WRITE_RGBA: u32 = 15;

/// A blend word: bits 0–3 write mask, 4–6 src, 7–9 dest, 10 op add, 11–13 src alpha, 14–16 dest alpha, 17 alpha op add.
pub fn blend(write_mask: u32, src: BlendFactor, dst: BlendFactor, src_alpha: BlendFactor, dst_alpha: BlendFactor) -> u32 {
    let mut w = write_mask & 0xF;
    if src != BlendFactor::None || dst != BlendFactor::None {
        w |= ((src as u32) << 4) | ((dst as u32) << 7) | (1 << 10);
    }
    if src_alpha != BlendFactor::None || dst_alpha != BlendFactor::None {
        w |= ((src_alpha as u32) << 11) | ((dst_alpha as u32) << 14) | (1 << 17);
    }
    w
}

/// Blend off, all channels written.
pub const BLEND_REPLACE: u32 = WRITE_RGBA;

/// A depth-stencil word: bit 0 depth write, 1–3 depth func, 4–6 stencil func, 7–8 stencil pass op.
pub const fn depth_stencil(depth_write: bool, depth: Compare, stencil: Compare, pass: StencilOp) -> u32 {
    (depth_write as u32) | ((depth as u32) << 1) | ((stencil as u32) << 4) | ((pass as u32) << 7)
}

/// No depth test, no write, no stencil (fullscreen passes).
pub const DEPTH_DISABLED: u32 = 0;

// Sampler words: bits 0–2 filter (1 nearest, 2 linear, 3–6 aniso, 7 comparison), 3 mip nearest, 4 mip linear, 5–6 /
// 7–8 / 9–10 address U/V/W {wrap, clamp, border, mirror}, 11 white border.
pub const TILE_BOTH: u32 = 0x000;
pub const TILE_VERTICAL: u32 = 0x020;
pub const TILE_HORIZONTAL: u32 = 0x080;
pub const NO_TILE: u32 = 0x2A0;
pub const FILTER_NOMIP_NEAREST: u32 = 1;
pub const FILTER_NOMIP_BILINEAR: u32 = 2;
pub const FILTER_NEAREST_MIP_NEAREST: u32 = 9;
pub const FILTER_LINEAR_MIP_NEAREST: u32 = 10;
pub const FILTER_TRILINEAR: u32 = 18;

/// The code samplers (Config.cpp s12–s15), matched to the captured descriptions.
pub mod code_samplers {
    use super::*;
    /// s12 `gTrilinearClampSampler`.
    pub const TRILINEAR_CLAMP: u32 = FILTER_TRILINEAR | NO_TILE;
    /// s13 `gBilinearClampSampler`: linear, mip point, clamp.
    pub const BILINEAR_CLAMP: u32 = FILTER_LINEAR_MIP_NEAREST | NO_TILE;
    /// s14 `gPointClampSampler`.
    pub const POINT_CLAMP: u32 = FILTER_NEAREST_MIP_NEAREST | NO_TILE;
    /// s15 `gCmpBilinearClampSampler`: comparison (GREATER), linear, mip point, clamp.
    pub const CMP_BILINEAR_CLAMP: u32 = 7 | 8 | NO_TILE;
    /// Post-FX `bilinearClamp`: linear, no mips, U/V clamp, W wrap (as captured).
    pub const POST_BILINEAR_CLAMP: u32 = FILTER_NOMIP_BILINEAR | TILE_VERTICAL | TILE_HORIZONTAL;
    /// Post-FX point clamp.
    pub const POST_POINT_CLAMP: u32 = FILTER_NOMIP_NEAREST | TILE_VERTICAL | TILE_HORIZONTAL;
}

/// Rasterizer inputs (`ToolsGfx_CreateRasterizerState` 0x140607F90).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RasterBits {
    pub cull: Cull,
    pub wireframe: bool,
    pub front_ccw: bool,
    pub depth_clip: bool,
    pub polygon_offset: PolygonOffset,
}

impl RasterBits {
    pub const fn cull(cull: Cull) -> RasterBits {
        RasterBits { cull, wireframe: false, front_ccw: false, depth_clip: true, polygon_offset: PolygonOffset::None }
    }

    /// Fullscreen passes: cull none.
    pub const FULLSCREEN: RasterBits = RasterBits::cull(Cull::None);

    /// Sun shadow cascades as captured: cull back, depth clip off, shadow-map bias (−4 / −4).
    pub const SUN_SHADOW: RasterBits =
        RasterBits { cull: Cull::Back, wireframe: false, front_ccw: false, depth_clip: false, polygon_offset: PolygonOffset::Shadowmap };
}

/// `ToolsGfx_PolygonOffsetToDepthBias` (0x140251760).
pub fn depth_bias(offset: PolygonOffset) -> (i32, f32, f32) {
    match offset {
        PolygonOffset::StaticDecal => (250, 2.0, 1e-6),
        PolygonOffset::WeaponImpact => (500, 4.0, 2e-6),
        PolygonOffset::Shadowmap => (-4, -4.0, -0.1),
        PolygonOffset::Tools => (-250, -2.0, -1e-6),
        PolygonOffset::None => (0, 0.0, 0.0),
    }
}

fn map_blend(f: u32) -> D3D11_BLEND {
    match f {
        1 => D3D11_BLEND_ZERO,
        3 => D3D11_BLEND_SRC_COLOR,
        4 => D3D11_BLEND_SRC_ALPHA,
        5 => D3D11_BLEND_INV_SRC_ALPHA,
        6 => D3D11_BLEND_INV_SRC1_ALPHA,
        7 => D3D11_BLEND_DEST_ALPHA,
        _ => D3D11_BLEND_ONE,
    }
}

/// One render target's blend from a word.
pub fn target_blend(word: u32) -> D3D11_RENDER_TARGET_BLEND_DESC {
    let (mut src, mut dst, mut src_a, mut dst_a) = ((word >> 4) & 7, (word >> 7) & 7, (word >> 11) & 7, (word >> 14) & 7);
    let enable = word & 0x3FFF0 != 0;
    // A zero colour or alpha half becomes ONE / ZERO / ADD.
    if src == 0 && dst == 0 {
        (src, dst) = (2, 1);
    }
    if src_a == 0 && dst_a == 0 {
        (src_a, dst_a) = (2, 1);
    }
    D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: enable.into(),
        SrcBlend: map_blend(src),
        DestBlend: map_blend(dst),
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: map_blend(src_a),
        DestBlendAlpha: map_blend(dst_a),
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: (word & 0xF) as u8,
    }
}

/// Reversed-Z compare: Less → GREATER, LessEqual → GREATER_EQUAL.
pub fn map_compare(c: u32) -> D3D11_COMPARISON_FUNC {
    match c {
        2 => D3D11_COMPARISON_EQUAL,
        3 => D3D11_COMPARISON_NOT_EQUAL,
        4 => D3D11_COMPARISON_GREATER,
        5 => D3D11_COMPARISON_GREATER_EQUAL,
        _ => D3D11_COMPARISON_ALWAYS,
    }
}

pub fn depth_stencil_desc(word: u32) -> D3D11_DEPTH_STENCIL_DESC {
    let (depth_func, stencil_func, pass) = ((word >> 1) & 7, (word >> 4) & 7, (word >> 7) & 3);
    let face = D3D11_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D11_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D11_STENCIL_OP_KEEP,
        StencilPassOp: match pass {
            2 => D3D11_STENCIL_OP_ZERO,
            3 => D3D11_STENCIL_OP_REPLACE,
            _ => D3D11_STENCIL_OP_KEEP,
        },
        StencilFunc: map_compare(stencil_func),
    };
    D3D11_DEPTH_STENCIL_DESC {
        DepthEnable: (word & 0xF != 0).into(),
        DepthWriteMask: if word & 1 != 0 { D3D11_DEPTH_WRITE_MASK_ALL } else { D3D11_DEPTH_WRITE_MASK_ZERO },
        DepthFunc: map_compare(depth_func),
        StencilEnable: (stencil_func != 0).into(),
        StencilReadMask: 0xFF,
        StencilWriteMask: 0xFF,
        FrontFace: face,
        BackFace: face,
    }
}

pub fn rasterizer_desc(bits: RasterBits) -> D3D11_RASTERIZER_DESC {
    let (bias, slope, clamp) = depth_bias(bits.polygon_offset);
    D3D11_RASTERIZER_DESC {
        FillMode: if bits.wireframe { D3D11_FILL_WIREFRAME } else { D3D11_FILL_SOLID },
        CullMode: match bits.cull {
            Cull::None => D3D11_CULL_NONE,
            Cull::Front => D3D11_CULL_FRONT,
            Cull::Back => D3D11_CULL_BACK,
        },
        FrontCounterClockwise: bits.front_ccw.into(),
        DepthBias: bias,
        DepthBiasClamp: clamp,
        SlopeScaledDepthBias: slope,
        DepthClipEnable: bits.depth_clip.into(),
        ScissorEnable: true.into(),
        MultisampleEnable: FALSE,
        AntialiasedLineEnable: FALSE,
    }
}

/// The filter table `T[2f + mipLinear]` from State.cpp.
fn filter_for(f: u32, mip_linear: bool) -> D3D11_FILTER {
    match (f, mip_linear) {
        (0 | 1, false) => D3D11_FILTER_MIN_MAG_MIP_POINT,
        (0 | 1, true) => D3D11_FILTER_MIN_MAG_POINT_MIP_LINEAR,
        (2, false) => D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
        (2, true) => D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        (3..=6, false) => D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
        (3..=6, true) => D3D11_FILTER_ANISOTROPIC,
        (_, false) => D3D11_FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT,
        (_, true) => D3D11_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR,
    }
}

fn map_address(a: u32) -> D3D11_TEXTURE_ADDRESS_MODE {
    match a {
        1 => D3D11_TEXTURE_ADDRESS_CLAMP,
        2 => D3D11_TEXTURE_ADDRESS_BORDER,
        3 => D3D11_TEXTURE_ADDRESS_MIRROR,
        _ => D3D11_TEXTURE_ADDRESS_WRAP,
    }
}

pub fn sampler_desc(bits: u32) -> D3D11_SAMPLER_DESC {
    let f = bits & 7;
    let border = if bits & 0x800 != 0 { 1.0 } else { 0.0 };
    D3D11_SAMPLER_DESC {
        Filter: filter_for(f, bits & 0x10 != 0),
        AddressU: map_address((bits >> 5) & 3),
        AddressV: map_address((bits >> 7) & 3),
        AddressW: map_address((bits >> 9) & 3),
        MipLODBias: 0.0,
        MaxAnisotropy: match f {
            3 => 2,
            4 => 4,
            5 => 8,
            6 => 16,
            _ => 1,
        },
        ComparisonFunc: if f == 7 { D3D11_COMPARISON_GREATER } else { D3D11_COMPARISON_NEVER },
        BorderColor: [border; 4],
        MinLOD: 0.0,
        MaxLOD: if bits & 0x18 != 0 { f32::MAX } else { 0.0 },
    }
}

/// Cached D3D11 state objects of one device, made from state words.
pub struct StateFactory {
    device: ID3D11Device,
    blend: RefCell<HashMap<Vec<u32>, ID3D11BlendState>>,
    depth: RefCell<HashMap<u32, ID3D11DepthStencilState>>,
    raster: RefCell<HashMap<RasterBits, ID3D11RasterizerState>>,
    samplers: RefCell<HashMap<u32, ID3D11SamplerState>>,
}

impl StateFactory {
    pub fn new(device: &ID3D11Device) -> StateFactory {
        StateFactory {
            device: device.clone(),
            blend: RefCell::default(),
            depth: RefCell::default(),
            raster: RefCell::default(),
            samplers: RefCell::default(),
        }
    }

    /// The blend state for 1–8 per-target words; independent blend when there's more than one.
    pub fn blend(&self, per_target: &[u32]) -> Result<ID3D11BlendState> {
        if let Some(s) = self.blend.borrow().get(per_target) {
            return Ok(s.clone());
        }
        let mut desc = D3D11_BLEND_DESC { AlphaToCoverageEnable: FALSE, IndependentBlendEnable: (per_target.len() > 1).into(), ..Default::default() };
        for (i, rt) in desc.RenderTarget.iter_mut().enumerate() {
            let word = per_target.get(i).copied().unwrap_or(if per_target.len() > 1 { 0 } else { per_target.first().copied().unwrap_or(0) });
            *rt = target_blend(word);
        }
        let mut state = None;
        // SAFETY: a valid descriptor.
        unsafe { self.device.CreateBlendState(&desc, Some(&mut state)) }?;
        let state = state.context("no blend state")?;
        self.blend.borrow_mut().insert(per_target.to_vec(), state.clone());
        Ok(state)
    }

    pub fn depth_stencil(&self, word: u32) -> Result<ID3D11DepthStencilState> {
        if let Some(s) = self.depth.borrow().get(&word) {
            return Ok(s.clone());
        }
        let mut state = None;
        // SAFETY: a valid descriptor.
        unsafe { self.device.CreateDepthStencilState(&depth_stencil_desc(word), Some(&mut state)) }?;
        let state = state.context("no depth-stencil state")?;
        self.depth.borrow_mut().insert(word, state.clone());
        Ok(state)
    }

    pub fn rasterizer(&self, bits: RasterBits) -> Result<ID3D11RasterizerState> {
        if let Some(s) = self.raster.borrow().get(&bits) {
            return Ok(s.clone());
        }
        let mut state = None;
        // SAFETY: a valid descriptor.
        unsafe { self.device.CreateRasterizerState(&rasterizer_desc(bits), Some(&mut state)) }?;
        let state = state.context("no rasterizer state")?;
        self.raster.borrow_mut().insert(bits, state.clone());
        Ok(state)
    }

    pub fn sampler(&self, bits: u32) -> Result<ID3D11SamplerState> {
        if let Some(s) = self.samplers.borrow().get(&bits) {
            return Ok(s.clone());
        }
        let mut state = None;
        // SAFETY: a valid descriptor.
        unsafe { self.device.CreateSamplerState(&sampler_desc(bits), Some(&mut state)) }?;
        let state = state.context("no sampler")?;
        self.samplers.borrow_mut().insert(bits, state.clone());
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_rnd_32_state_words_decode_like_toolsgfx() {
        // SSS blur blends from the C#: 152736 | RGBA and 169248 | RGBA.
        assert_eq!(blend(WRITE_RGBA, BlendFactor::One, BlendFactor::Zero, BlendFactor::One, BlendFactor::Zero), 152_736 | 15);
        assert_eq!(blend(WRITE_RGBA, BlendFactor::One, BlendFactor::One, BlendFactor::One, BlendFactor::One), 169_248 | 15);
        // Blur depth-stencil word 160.
        assert_eq!(depth_stencil(false, Compare::Disable, Compare::Equal, StencilOp::Keep), 160);
        let d = depth_stencil_desc(depth_stencil(true, Compare::LessEqual, Compare::Always, StencilOp::Replace));
        assert_eq!(d.DepthFunc, D3D11_COMPARISON_GREATER_EQUAL);
        assert_eq!(d.FrontFace.StencilPassOp, D3D11_STENCIL_OP_REPLACE);
        let s = sampler_desc(code_samplers::CMP_BILINEAR_CLAMP);
        assert_eq!((s.Filter, s.ComparisonFunc, s.MaxLOD), (D3D11_FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT, D3D11_COMPARISON_GREATER, f32::MAX));
        let p = sampler_desc(code_samplers::POST_BILINEAR_CLAMP);
        assert_eq!((p.AddressU, p.AddressV, p.AddressW, p.MaxLOD), (D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE_ADDRESS_WRAP, 0.0));
        let b = target_blend(BLEND_REPLACE);
        assert!(!b.BlendEnable.as_bool());
        assert_eq!((b.SrcBlend, b.DestBlend, b.RenderTargetWriteMask), (D3D11_BLEND_ONE, D3D11_BLEND_ZERO, 15));
    }
}
