//! Size facts about the DXGI formats ToolsGfx uses (C# `FormatInfo`).

use windows::Win32::Graphics::Dxgi::Common::*;

/// BC1–BC7 (4×4 blocks).
pub fn is_block_compressed(f: DXGI_FORMAT) -> bool {
    (DXGI_FORMAT_BC1_TYPELESS.0..=DXGI_FORMAT_BC5_SNORM.0).contains(&f.0) || (DXGI_FORMAT_BC6H_TYPELESS.0..=DXGI_FORMAT_BC7_UNORM_SRGB.0).contains(&f.0)
}

/// Bytes per 4×4 block for BC formats, bytes per pixel otherwise.
pub fn bytes_per_element(f: DXGI_FORMAT) -> u32 {
    match f {
        DXGI_FORMAT_BC1_TYPELESS | DXGI_FORMAT_BC1_UNORM | DXGI_FORMAT_BC1_UNORM_SRGB | DXGI_FORMAT_BC4_TYPELESS | DXGI_FORMAT_BC4_UNORM
        | DXGI_FORMAT_BC4_SNORM => 8,
        _ if is_block_compressed(f) => 16,
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32B32A32_UINT | DXGI_FORMAT_R32G32B32A32_SINT => 16,
        DXGI_FORMAT_R32G32B32_TYPELESS | DXGI_FORMAT_R32G32B32_FLOAT | DXGI_FORMAT_R32G32B32_UINT | DXGI_FORMAT_R32G32B32_SINT => 12,
        DXGI_FORMAT_R16G16B16A16_TYPELESS
        | DXGI_FORMAT_R16G16B16A16_FLOAT
        | DXGI_FORMAT_R16G16B16A16_UNORM
        | DXGI_FORMAT_R16G16B16A16_UINT
        | DXGI_FORMAT_R16G16B16A16_SNORM
        | DXGI_FORMAT_R16G16B16A16_SINT
        | DXGI_FORMAT_R32G32_TYPELESS
        | DXGI_FORMAT_R32G32_FLOAT
        | DXGI_FORMAT_R32G32_UINT
        | DXGI_FORMAT_R32G32_SINT
        | DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
        | DXGI_FORMAT_X32_TYPELESS_G8X24_UINT => 8,
        DXGI_FORMAT_R8G8_TYPELESS
        | DXGI_FORMAT_R8G8_UNORM
        | DXGI_FORMAT_R8G8_UINT
        | DXGI_FORMAT_R8G8_SNORM
        | DXGI_FORMAT_R8G8_SINT
        | DXGI_FORMAT_R16_TYPELESS
        | DXGI_FORMAT_R16_FLOAT
        | DXGI_FORMAT_D16_UNORM
        | DXGI_FORMAT_R16_UNORM
        | DXGI_FORMAT_R16_UINT
        | DXGI_FORMAT_R16_SNORM
        | DXGI_FORMAT_R16_SINT
        | DXGI_FORMAT_B5G6R5_UNORM
        | DXGI_FORMAT_B5G5R5A1_UNORM => 2,
        DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R8_UINT | DXGI_FORMAT_R8_SNORM | DXGI_FORMAT_R8_SINT | DXGI_FORMAT_A8_UNORM => 1,
        _ => 4,
    }
}

/// Row pitch, slice pitch and rows of one tightly packed mip level.
pub fn pitch(f: DXGI_FORMAT, width: u32, height: u32) -> (u32, u32, u32) {
    if is_block_compressed(f) {
        let bw = width.div_ceil(4).max(1);
        let bh = height.div_ceil(4).max(1);
        let row = bw * bytes_per_element(f);
        return (row, row * bh, bh);
    }
    let row = width.max(1) * bytes_per_element(f);
    (row, row * height.max(1), height.max(1))
}

/// The typeless parent, for a texture that needs both an sRGB and a linear view.
pub fn to_typeless(f: DXGI_FORMAT) -> DXGI_FORMAT {
    match f {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_UINT => DXGI_FORMAT_R8G8B8A8_TYPELESS,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_TYPELESS,
        DXGI_FORMAT_R10G10B10A2_UNORM | DXGI_FORMAT_R10G10B10A2_UINT => DXGI_FORMAT_R10G10B10A2_TYPELESS,
        DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_D16_UNORM => DXGI_FORMAT_R16_TYPELESS,
        DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_UINT => DXGI_FORMAT_R32_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => DXGI_FORMAT_R32G8X24_TYPELESS,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => DXGI_FORMAT_R24G8_TYPELESS,
        DXGI_FORMAT_BC1_UNORM | DXGI_FORMAT_BC1_UNORM_SRGB => DXGI_FORMAT_BC1_TYPELESS,
        DXGI_FORMAT_BC2_UNORM | DXGI_FORMAT_BC2_UNORM_SRGB => DXGI_FORMAT_BC2_TYPELESS,
        DXGI_FORMAT_BC3_UNORM | DXGI_FORMAT_BC3_UNORM_SRGB => DXGI_FORMAT_BC3_TYPELESS,
        DXGI_FORMAT_BC7_UNORM | DXGI_FORMAT_BC7_UNORM_SRGB => DXGI_FORMAT_BC7_TYPELESS,
        _ => f,
    }
}

pub fn mip_dimension(size: u32, mip: u32) -> u32 {
    (size >> mip).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_formats_pitch_by_blocks() {
        assert_eq!(pitch(DXGI_FORMAT_BC1_UNORM, 64, 32), (128, 1024, 8));
        assert_eq!(pitch(DXGI_FORMAT_BC7_UNORM, 2, 2), (16, 16, 1));
        assert_eq!(pitch(DXGI_FORMAT_R8G8_UNORM, 3, 5), (6, 30, 5));
        assert_eq!(to_typeless(DXGI_FORMAT_BC7_UNORM_SRGB), DXGI_FORMAT_BC7_TYPELESS);
    }
}
