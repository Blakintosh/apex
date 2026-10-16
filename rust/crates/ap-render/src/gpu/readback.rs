//! GPU → CPU copies of any target the frame makes (C# `Readback`, `PackedFloat`), for diagnostics and per-pass checks.
//! 8-bit frames for thumbnails come from `viewport::read_texture`.

use anyhow::{Context as _, Result, bail};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::format::{mip_dimension, pitch};

/// One subresource, tightly packed, in the texture's own format.
pub struct ReadbackImage {
    pub format: DXGI_FORMAT,
    pub width: u32,
    pub height: u32,
    pub row_pitch: u32,
    pub data: Vec<u8>,
}

/// Copies subresource (`mip`, `slice`) of a 2D texture to the CPU through a staging texture.
pub fn read_subresource(device: &ID3D11Device, context: &ID3D11DeviceContext, texture: &ID3D11Texture2D, mip: u32, slice: u32) -> Result<ReadbackImage> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture; valid out-parameter.
    unsafe { texture.GetDesc(&mut desc) };
    let (w, h) = (mip_dimension(desc.Width, mip), mip_dimension(desc.Height, mip));
    let staging = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut s = None;
    // SAFETY: a valid staging descriptor.
    unsafe { device.CreateTexture2D(&staging, None, Some(&mut s)) }?;
    let s = s.context("no staging texture")?;
    let (row, slice_pitch, rows) = pitch(desc.Format, w, h);
    let mut data = vec![0u8; slice_pitch as usize];
    // SAFETY: copies one subresource of matching size and format; the mapped rows are read within their pitch and the
    // texture is unmapped before it goes.
    unsafe {
        context.CopySubresourceRegion(&s, 0, 0, 0, 0, texture, mip + slice * desc.MipLevels, None);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for y in 0..rows as usize {
            let src = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize), row as usize);
            data[y * row as usize..(y + 1) * row as usize].copy_from_slice(src);
        }
        context.Unmap(&s, 0);
    }
    Ok(ReadbackImage { format: desc.Format, width: w, height: h, row_pitch: row, data })
}

/// An 8-bit RGBA/BGRA, R8 or R11G11B10 image as RGBA8 (HDR scaled by `hdr_scale`, clamped, written linearly).
pub fn to_rgba8(img: &ReadbackImage, hdr_scale: f32) -> Result<Vec<u8>> {
    let mut rgba = vec![0u8; img.width as usize * img.height as usize * 4];
    let to_byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    for y in 0..img.height as usize {
        for x in 0..img.width as usize {
            let o = (y * img.width as usize + x) * 4;
            let row = y * img.row_pitch as usize;
            match img.format {
                DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS => {
                    rgba[o..o + 4].copy_from_slice(&img.data[row + x * 4..row + x * 4 + 4]);
                }
                DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS => {
                    let s = &img.data[row + x * 4..row + x * 4 + 4];
                    rgba[o..o + 4].copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                }
                DXGI_FORMAT_R11G11B10_FLOAT => {
                    let s = &img.data[row + x * 4..row + x * 4 + 4];
                    let (r, g, b) = unpack_r11g11b10(u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
                    rgba[o..o + 4].copy_from_slice(&[to_byte(r * hdr_scale), to_byte(g * hdr_scale), to_byte(b * hdr_scale), 255]);
                }
                DXGI_FORMAT_R8_UNORM => {
                    let v = img.data[row + x];
                    rgba[o..o + 4].copy_from_slice(&[v, v, v, 255]);
                }
                f => bail!("to_rgba8 doesn't handle format {}", f.0),
            }
        }
    }
    Ok(rgba)
}

/// One R11G11B10_FLOAT texel (R bits 0–10, G 11–21, B 22–31).
pub fn unpack_r11g11b10(v: u32) -> (f32, f32, f32) {
    (unpack(v & 0x7FF, 6), unpack((v >> 11) & 0x7FF, 6), unpack((v >> 22) & 0x3FF, 5))
}

fn unpack(bits: u32, mantissa_bits: u32) -> f32 {
    let exp = bits >> mantissa_bits;
    let man = bits & ((1 << mantissa_bits) - 1);
    if exp == 0 {
        return man as f32 * 2f32.powi(-14 - mantissa_bits as i32);
    }
    if exp == 31 {
        return if man == 0 { f32::INFINITY } else { f32::NAN };
    }
    f32::from_bits(((exp + 127 - 15) << 23) | (man << (23 - mantissa_bits)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_floats_unpack() {
        // 1.0 in an 11-bit float: exponent 15, mantissa 0.
        let one = 15 << 6;
        assert_eq!(unpack_r11g11b10(one | (one << 11) | ((15 << 5) << 22)), (1.0, 1.0, 1.0));
        assert_eq!(unpack_r11g11b10(0), (0.0, 0.0, 0.0));
    }
}
