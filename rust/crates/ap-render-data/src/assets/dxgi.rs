//! DXGI format helpers for the formats the ToolsGfx image cache contains (C# `DxgiFormats`; numeric `DXGI_FORMAT`).

pub const R16G16B16A16_FLOAT: u32 = 10;
pub const R10G10B10A2_UNORM: u32 = 24;
pub const R8G8B8A8_UNORM: u32 = 28;
pub const R8G8B8A8_UNORM_SRGB: u32 = 29;
pub const R8G8_UNORM: u32 = 49;
pub const R8_UNORM: u32 = 61;
pub const BC1_UNORM: u32 = 71;
pub const BC1_UNORM_SRGB: u32 = 72;
pub const BC2_UNORM: u32 = 74;
pub const BC2_UNORM_SRGB: u32 = 75;
pub const BC3_UNORM: u32 = 77;
pub const BC3_UNORM_SRGB: u32 = 78;
pub const BC4_UNORM: u32 = 80;
pub const BC5_UNORM: u32 = 83;
pub const BC6H_UF16: u32 = 95;
pub const BC7_UNORM: u32 = 98;
pub const BC7_UNORM_SRGB: u32 = 99;

/// True for BC1..BC7.
pub fn is_block_compressed(format: u32) -> bool {
    matches!(format, 70..=84 | 94..=99)
}

/// Bytes per 4x4 block (BC1/BC4 = 8, others 16); 0 when not block compressed.
pub fn block_bytes(format: u32) -> u32 {
    match format {
        70..=72 | 79..=81 => 8,
        _ if is_block_compressed(format) => 16,
        _ => 0,
    }
}

/// True for the `*_SRGB` formats.
pub fn is_srgb(format: u32) -> bool {
    matches!(format, 29 | 72 | 75 | 78 | 91 | 93 | 99)
}

/// The linear (UNORM) twin of an sRGB format, else the format itself.
pub fn to_linear(format: u32) -> u32 {
    match format {
        29 => 28,
        72 => 71,
        75 => 74,
        78 => 77,
        99 => 98,
        other => other,
    }
}

/// The sRGB twin of a UNORM format, else the format itself.
pub fn to_srgb(format: u32) -> u32 {
    match format {
        28 => 29,
        71 => 72,
        74 => 75,
        77 => 78,
        98 => 99,
        other => other,
    }
}

/// Short display name.
pub fn name(format: u32) -> String {
    match format {
        R16G16B16A16_FLOAT => "R16G16B16A16_FLOAT",
        R10G10B10A2_UNORM => "R10G10B10A2_UNORM",
        R8G8B8A8_UNORM => "R8G8B8A8_UNORM",
        R8G8B8A8_UNORM_SRGB => "R8G8B8A8_UNORM_SRGB",
        R8G8_UNORM => "R8G8_UNORM",
        R8_UNORM => "R8_UNORM",
        BC1_UNORM => "BC1_UNORM",
        BC1_UNORM_SRGB => "BC1_UNORM_SRGB",
        BC2_UNORM => "BC2_UNORM",
        BC2_UNORM_SRGB => "BC2_UNORM_SRGB",
        BC3_UNORM => "BC3_UNORM",
        BC3_UNORM_SRGB => "BC3_UNORM_SRGB",
        BC4_UNORM => "BC4_UNORM",
        BC5_UNORM => "BC5_UNORM",
        BC6H_UF16 => "BC6H_UF16",
        BC7_UNORM => "BC7_UNORM",
        BC7_UNORM_SRGB => "BC7_UNORM_SRGB",
        other => return format!("DXGI_{other}"),
    }
    .to_string()
}
