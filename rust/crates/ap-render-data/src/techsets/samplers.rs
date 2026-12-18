//! Techsetdef sampler strings to ToolsGfx sampler state bits to a `D3D11_SAMPLER_DESC` (C# `SamplerStates`,
//! materials.md §3.3).

use ap_gdf::ci::lower_char;

use super::states::ComparisonFunction;

/// `D3D11_FILTER` values ToolsGfx produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum TextureFilter {
    MinMagMipPoint = 0x00,
    MinMagPointMipLinear = 0x01,
    MinMagLinearMipPoint = 0x14,
    MinMagMipLinear = 0x15,
    Anisotropic = 0x55,
    ComparisonMinMagLinearMipPoint = 0x94,
    ComparisonMinMagMipLinear = 0x95,
}

/// `D3D11_TEXTURE_ADDRESS_MODE` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum TextureAddressMode {
    Wrap = 1,
    Mirror = 2,
    Clamp = 3,
    Border = 4,
}

/// A `D3D11_SAMPLER_DESC`, built as `ToolsGfx_CreateSamplerState` (0x140607B90) builds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SamplerDescription {
    pub filter: TextureFilter,
    pub address_u: TextureAddressMode,
    pub address_v: TextureAddressMode,
    pub address_w: TextureAddressMode,
    pub mip_lod_bias: f32,
    pub max_anisotropy: u32,
    pub comparison: ComparisonFunction,
    pub border_color: [f32; 4],
    pub min_lod: f32,
    pub max_lod: f32,
}

fn normalise(s: &str) -> String {
    s.trim().trim_end_matches('*').trim().chars().map(lower_char).collect()
}

/// The address bits of a `tile` string, or `None` when unknown (a trailing `*` and case don't matter).
pub fn tile_bits(tile: &str) -> Option<u32> {
    Some(match normalise(tile).as_str() {
        "tile both" => 0x000,
        "tile vertical" => 0x020,
        "tile horizontal" => 0x080,
        "no tile" => 0x2A0,
        "mirror both" => 0x1E0,
        "mirror vertical" => 0x060,
        "mirror horizontal" => 0x180,
        _ => return None,
    })
}

/// The filter code of a `filter` string, or `None` when unknown.
pub fn filter_bits(filter: &str) -> Option<u32> {
    Some(match normalise(filter).as_str() {
        "nomip nearest" | "nearest (mip none)" => 1,
        "nomip bilinear" | "linear (mip none)" => 2,
        "nearest (mip nearest)" => 9,
        "mip (1x bilinear)" | "linear (mip nearest)" => 10,
        "mip standard (2x bilinear)" => 11,
        "mip expensive (4x bilinear)" => 12,
        "mip (1x trilinear)" | "linear (mip linear)" => 18,
        "mip more expensive (2x trilinear)" | "aniso2x (mip linear)" => 19,
        "mip most expensive (4x trilinear)" | "aniso4x (mip linear)" => 20,
        "aniso8x (mip linear)" => 21,
        "aniso16x (mip linear)" => 22,
        _ => return None,
    })
}

/// The sampler description of state bits (`tileBits | filterCode`): `bits & 7` picks point, linear or aniso 2 to 16;
/// `bits & 0x10` is mip linear and `bits & 0x18` any mips; the address modes sit at bits 5, 7 and 9, the border
/// colour at bit 11; comparison is GREATER. `mip_lod_bias` is APE's global MipLODBias dvar (0x1416AB8C0, 0 in
/// practice).
pub fn sampler_from_bits(bits: u32, mip_lod_bias: f32) -> SamplerDescription {
    use TextureAddressMode as A;
    use TextureFilter as F;
    let f = (bits & 7) as usize;
    let mip_linear = bits & 0x10 != 0;
    let mip_any = bits & 0x18 != 0;
    const TABLE: [TextureFilter; 16] = [
        F::MinMagMipPoint,
        F::MinMagPointMipLinear, // f = 0
        F::MinMagMipPoint,
        F::MinMagPointMipLinear, // 1: nearest
        F::MinMagLinearMipPoint,
        F::MinMagMipLinear, // 2: linear
        F::MinMagLinearMipPoint,
        F::Anisotropic, // 3: aniso2
        F::MinMagLinearMipPoint,
        F::Anisotropic, // 4: aniso4
        F::MinMagLinearMipPoint,
        F::Anisotropic, // 5: aniso8
        F::MinMagLinearMipPoint,
        F::Anisotropic, // 6: aniso16
        F::ComparisonMinMagLinearMipPoint,
        F::ComparisonMinMagMipLinear, // 7
    ];
    const ANISO: [u32; 8] = [1, 1, 1, 2, 4, 8, 16, 1];
    const ADDRESS: [TextureAddressMode; 4] = [A::Wrap, A::Clamp, A::Border, A::Mirror];
    let border = if bits & 0x800 != 0 { 1.0 } else { 0.0 };
    SamplerDescription {
        filter: TABLE[2 * f + usize::from(mip_linear)],
        address_u: ADDRESS[((bits >> 5) & 3) as usize],
        address_v: ADDRESS[((bits >> 7) & 3) as usize],
        address_w: ADDRESS[((bits >> 9) & 3) as usize],
        mip_lod_bias,
        max_anisotropy: ANISO[f],
        comparison: ComparisonFunction::Greater,
        border_color: [border; 4],
        min_lod: 0.0,
        max_lod: if mip_any { f32::MAX } else { 0.0 },
    }
}
