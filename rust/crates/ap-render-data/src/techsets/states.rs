//! The pipeline state a techsetdef `State` element compiles to (C# `StateDescriptions`, materials.md §4), following
//! APE's GFXS bit path (`Techset_ParseStateMap` 0x140468240, then the State.cpp creators). The enum values equal the
//! D3D11 ones, so the GPU side casts them directly.

use ap_gdf::ci::lower_char;

use super::syntax::{TsFields, TsValue, ValueKind};
use super::unit::TechsetUnit;

/// `D3D11_BLEND` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BlendFactor {
    Zero = 1,
    One = 2,
    SrcColor = 3,
    InvSrcColor = 4,
    SrcAlpha = 5,
    InvSrcAlpha = 6,
    DestAlpha = 7,
    InvDestAlpha = 8,
    DestColor = 9,
    InvDestColor = 10,
    Src1Alpha = 18,
    InvSrc1Alpha = 19,
}

/// `D3D11_BLEND_OP` values (ToolsGfx only ever adds).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BlendOperation {
    Add = 1,
    Subtract = 2,
    ReverseSubtract = 3,
    Min = 4,
    Max = 5,
}

/// `D3D11_COLOR_WRITE_ENABLE` bits: red 1, green 2, blue 4, alpha 8.
pub type ColorWriteMask = u8;

/// `D3D11_COMPARISON_FUNC` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ComparisonFunction {
    Never = 1,
    Less = 2,
    Equal = 3,
    LessEqual = 4,
    Greater = 5,
    NotEqual = 6,
    GreaterEqual = 7,
    Always = 8,
}

/// `D3D11_STENCIL_OP` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum StencilOperation {
    Keep = 1,
    Zero = 2,
    Replace = 3,
    IncrementSaturate = 4,
    DecrementSaturate = 5,
    Invert = 6,
    Increment = 7,
    Decrement = 8,
}

/// `D3D11_CULL_MODE` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum CullMode {
    None = 1,
    Front = 2,
    Back = 3,
}

/// `D3D11_FILL_MODE` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum FillMode {
    Wireframe = 2,
    Solid = 3,
}

/// The techsetdef `polygonOffset` presets (depth bias).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolygonOffset {
    None,
    StaticDecal,
    WeaponImpact,
    Shadowmap,
    Tools,
}

/// One render target's blend (`D3D11_RENDER_TARGET_BLEND_DESC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderTargetBlend {
    pub blend_enable: bool,
    pub src_blend: BlendFactor,
    pub dest_blend: BlendFactor,
    pub blend_op: BlendOperation,
    pub src_blend_alpha: BlendFactor,
    pub dest_blend_alpha: BlendFactor,
    pub blend_op_alpha: BlendOperation,
    pub write_mask: ColorWriteMask,
}

impl RenderTargetBlend {
    /// Blending off, every channel written.
    pub const OPAQUE: RenderTargetBlend = RenderTargetBlend {
        blend_enable: false,
        src_blend: BlendFactor::One,
        dest_blend: BlendFactor::Zero,
        blend_op: BlendOperation::Add,
        src_blend_alpha: BlendFactor::One,
        dest_blend_alpha: BlendFactor::Zero,
        blend_op_alpha: BlendOperation::Add,
        write_mask: 15,
    };
}

/// A `D3D11_BLEND_DESC`: always 8 render targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlendDescription {
    pub alpha_to_coverage: bool,
    pub independent_blend: bool,
    pub render_targets: [RenderTargetBlend; 8],
}

/// One stencil face (`D3D11_DEPTH_STENCILOP_DESC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StencilFaceDescription {
    pub fail_op: StencilOperation,
    pub depth_fail_op: StencilOperation,
    pub pass_op: StencilOperation,
    pub function: ComparisonFunction,
}

/// A `D3D11_DEPTH_STENCIL_DESC`. The depth function is already mapped to reversed Z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthStencilDescription {
    pub depth_enable: bool,
    pub depth_write: bool,
    pub depth_function: ComparisonFunction,
    pub stencil_enable: bool,
    pub stencil_read_mask: u8,
    pub stencil_write_mask: u8,
    pub front_face: StencilFaceDescription,
    pub back_face: StencilFaceDescription,
}

/// A `D3D11_RASTERIZER_DESC`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RasterizerDescription {
    pub fill_mode: FillMode,
    pub cull_mode: CullMode,
    pub front_counter_clockwise: bool,
    pub depth_bias: i32,
    pub depth_bias_clamp: f32,
    pub slope_scaled_depth_bias: f32,
    pub depth_clip_enable: bool,
    pub scissor_enable: bool,
    pub multisample_enable: bool,
    pub antialiased_line_enable: bool,
}

/// A compiled techsetdef `State`.
#[derive(Clone, Debug, PartialEq)]
pub struct StateDescription {
    /// The state's name as the technique names it (an inline state gets the technique's name).
    pub name: String,
    pub blend: BlendDescription,
    /// Reversed Z.
    pub depth_stencil: DepthStencilDescription,
    /// Front face clockwise and scissor on, as APE creates it.
    pub rasterizer: RasterizerDescription,
    /// `stencilRef`, 255 by default.
    pub stencil_ref: i32,
    /// The depth-bias preset the rasterizer's bias came from.
    pub polygon_offset: PolygonOffset,
}

impl StateDescription {
    /// True when any render target blends (APE's opaque/transparent validation uses this).
    pub fn is_blending(&self) -> bool {
        self.blend.render_targets.iter().any(|r| r.blend_enable)
    }
}

/// The depth bias of a polygonOffset preset (`ToolsGfx_PolygonOffsetToDepthBias` 0x140251760): (bias, slope, clamp).
pub fn depth_bias(offset: PolygonOffset) -> (i32, f32, f32) {
    match offset {
        PolygonOffset::StaticDecal => (250, 2.0, 1e-6),
        PolygonOffset::WeaponImpact => (500, 4.0, 2e-6),
        PolygonOffset::Shadowmap => (-4, -4.0, -0.1),
        PolygonOffset::Tools => (-250, -2.0, -1e-6),
        PolygonOffset::None => (0, 0.0, 0.0),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Disable,
    Always,
    Equal,
    NotEqual,
    Less,
    LessEqual,
}

/// ToolsGfx renders with reversed Z: Less → Greater, LessEqual → GreaterEqual, Disable and Always → Always.
fn to_reversed_z(c: Compare) -> ComparisonFunction {
    match c {
        Compare::Equal => ComparisonFunction::Equal,
        Compare::NotEqual => ComparisonFunction::NotEqual,
        Compare::Less => ComparisonFunction::Greater,
        Compare::LessEqual => ComparisonFunction::GreaterEqual,
        Compare::Disable | Compare::Always => ComparisonFunction::Always,
    }
}

fn lower(s: &str) -> String {
    s.chars().map(lower_char).collect()
}

fn parse_bool(s: Option<&str>) -> bool {
    s.is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
}

/// Compiles a resolved `State` element named `name`. Unknown values are warnings on the unit.
pub(crate) fn compile_state(unit: &TechsetUnit, name: &str, state: &TsFields) -> StateDescription {
    // Blend: "blendState" applies to every render target, "blendStateN" overrides target N.
    let common = state.first("blendState").map_or(RenderTargetBlend::OPAQUE, |v| compile_blend(unit, v));
    let rts: [RenderTargetBlend; 8] =
        std::array::from_fn(|i| state.first(&format!("blendState{i}")).map_or(common, |v| compile_blend(unit, v)));
    let independent = rts[1..].iter().any(|r| *r != rts[0]);
    let blend = BlendDescription { alpha_to_coverage: false, independent_blend: independent, render_targets: rts };

    // Depth: enabled when written or tested.
    let depth_test = parse_compare(unit, state.text("depthTest").unwrap_or("disable"));
    let depth_write = parse_bool(state.text("depthWrite"));
    let depth_enable = depth_write || depth_test != Compare::Disable;

    let front = state.first("stencilFront").and_then(|v| compile_stencil(unit, v));
    let back = state.first("stencilBack").and_then(|v| compile_stencil(unit, v));
    // APE's D3D path keeps one stencil word for both faces (the back face is the front face).
    let stencil = front.or(back);
    let face = stencil.unwrap_or(StencilFaceDescription {
        fail_op: StencilOperation::Keep,
        depth_fail_op: StencilOperation::Keep,
        pass_op: StencilOperation::Keep,
        function: ComparisonFunction::Always,
    });
    let depth_stencil = DepthStencilDescription {
        depth_enable,
        depth_write,
        depth_function: to_reversed_z(depth_test),
        stencil_enable: stencil.is_some(),
        stencil_read_mask: 0xFF,
        stencil_write_mask: 0xFF,
        front_face: face,
        back_face: face,
    };

    let cull = match lower(state.text("cull").unwrap_or("back")).as_str() {
        "none" => CullMode::None,
        "front" => CullMode::Front,
        "back" => CullMode::Back,
        other => {
            unit.warn(format!("state '{name}': unknown cull '{other}'"));
            CullMode::Back
        }
    };
    let offset = parse_polygon_offset(unit, state.text("polygonOffset"));
    let (bias, slope, clamp) = depth_bias(offset);
    let rasterizer = RasterizerDescription {
        fill_mode: if parse_bool(state.text("wireframe")) { FillMode::Wireframe } else { FillMode::Solid },
        cull_mode: cull,
        front_counter_clockwise: false,
        depth_bias: bias,
        depth_bias_clamp: clamp,
        slope_scaled_depth_bias: slope,
        depth_clip_enable: true,
        scissor_enable: true,
        multisample_enable: false,
        antialiased_line_enable: false,
    };
    let stencil_ref = state.text("stencilRef").and_then(parse_int).unwrap_or(255);
    StateDescription { name: name.to_owned(), blend, depth_stencil, rasterizer, stencil_ref, polygon_offset: offset }
}

/// `int.TryParse` with the integer style: surrounding white space and one leading sign.
pub(crate) fn parse_int(s: &str) -> Option<i32> {
    let t = s.trim_matches(|c: char| matches!(c, '\u{9}'..='\u{d}' | ' '));
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

fn parse_compare(unit: &TechsetUnit, s: &str) -> Compare {
    match lower(s).as_str() {
        "disable" | "" => Compare::Disable,
        "always" => Compare::Always,
        "equal" => Compare::Equal,
        "notequal" => Compare::NotEqual,
        "less" => Compare::Less,
        "lessequal" => Compare::LessEqual,
        _ => {
            unit.warn(format!("unknown compare function '{s}'"));
            Compare::Disable
        }
    }
}

fn parse_polygon_offset(unit: &TechsetUnit, s: Option<&str>) -> PolygonOffset {
    match lower(s.unwrap_or("")).as_str() {
        "" | "0" | "none" => PolygonOffset::None,
        "static decal" => PolygonOffset::StaticDecal,
        "weapon impact" => PolygonOffset::WeaponImpact,
        "shadowmap" => PolygonOffset::Shadowmap,
        "tools" => PolygonOffset::Tools,
        _ => {
            unit.warn(format!("unknown polygonOffset '{}'", s.unwrap_or("")));
            PolygonOffset::None
        }
    }
}

/// A state reference: a named element of `ty`, or an inline `Type() { ... }`.
fn resolve_ref(unit: &TechsetUnit, v: &TsValue, ty: &str) -> Option<TsFields> {
    if v.is_text() {
        let f = unit.resolve_named(ty, &v.text);
        if f.is_none() {
            unit.warn(format!("{ty} '{}' not found", v.text));
        }
        return f;
    }
    (v.kind == ValueKind::Call).then(|| unit.resolve_inline(ty, v))
}

fn compile_blend(unit: &TechsetUnit, v: &TsValue) -> RenderTargetBlend {
    let Some(f) = resolve_ref(unit, v, "BlendState") else { return RenderTargetBlend::OPAQUE };
    let mask = lower(f.text("writeChannels").unwrap_or("rgba")).chars().fold(0u8, |m, ch| {
        m | match ch {
            'r' => 1,
            'g' => 2,
            'b' => 4,
            'a' => 8,
            _ => 0,
        }
    });
    let color = blend_half(unit, &f, "color");
    let alpha = blend_half(unit, &f, "alpha");
    let enable = color.is_some() || alpha.is_some();
    // A disabled half becomes ONE/ZERO/ADD (ToolsGfx_CreateBlendState 0x1406064C0).
    let (cs, cd) = color.unwrap_or((BlendFactor::One, BlendFactor::Zero));
    let (asrc, adst) = alpha.unwrap_or((BlendFactor::One, BlendFactor::Zero));
    RenderTargetBlend {
        blend_enable: enable,
        src_blend: cs,
        dest_blend: cd,
        blend_op: BlendOperation::Add,
        src_blend_alpha: asrc,
        dest_blend_alpha: adst,
        blend_op_alpha: BlendOperation::Add,
        write_mask: mask,
    }
}

fn blend_half(unit: &TechsetUnit, f: &TsFields, prefix: &str) -> Option<(BlendFactor, BlendFactor)> {
    let func = lower(f.text(&format!("{prefix}BlendFunc")).unwrap_or("disable"));
    if func == "disable" {
        return None;
    }
    if func != "add" {
        unit.warn(format!("unsupported blend func '{func}' (ToolsGfx only has Add)"));
    }
    Some((
        factor(unit, f.text(&format!("{prefix}BlendSrc")), BlendFactor::One),
        factor(unit, f.text(&format!("{prefix}BlendDst")), BlendFactor::Zero),
    ))
}

fn factor(unit: &TechsetUnit, s: Option<&str>, fallback: BlendFactor) -> BlendFactor {
    match lower(s.unwrap_or("")).as_str() {
        "" => fallback,
        "zero" => BlendFactor::Zero,
        "one" => BlendFactor::One,
        "srccolor" => BlendFactor::SrcColor,
        "srcalpha" => BlendFactor::SrcAlpha,
        "invsrcalpha" => BlendFactor::InvSrcAlpha,
        "invsrc1alpha" => BlendFactor::InvSrc1Alpha,
        "destalpha" => BlendFactor::DestAlpha,
        // Not in APE's factor table (used by "invmultiply"); mapped to the obvious D3D factor.
        "invsrccolor" => BlendFactor::InvSrcColor,
        _ => {
            unit.warn(format!("unknown blend factor '{}'", s.unwrap_or("")));
            fallback
        }
    }
}

fn compile_stencil(unit: &TechsetUnit, v: &TsValue) -> Option<StencilFaceDescription> {
    let f = resolve_ref(unit, v, "StencilState")?;
    if !parse_bool(f.text("enable")) {
        return None;
    }
    let func = parse_compare(unit, f.text("func").unwrap_or("disable"));
    if func == Compare::Disable {
        return None;
    }
    // Only the pass op is carried in the GFXS word ({KEEP, KEEP, ZERO, REPLACE}); fail and zfail are KEEP.
    let pass = match lower(f.text("opPass").unwrap_or("keep")).as_str() {
        "zero" => StencilOperation::Zero,
        "replace" => StencilOperation::Replace,
        _ => StencilOperation::Keep,
    };
    Some(StencilFaceDescription {
        fail_op: StencilOperation::Keep,
        depth_fail_op: StencilOperation::Keep,
        pass_op: pass,
        function: to_reversed_z(func),
    })
}
