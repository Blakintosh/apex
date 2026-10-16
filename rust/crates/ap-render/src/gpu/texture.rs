//! Textures and their views (C# `GpuTexture`, `TextureData`, `TargetDesc`). Render targets follow the engine's
//! table convention: typeless storage with separate RTV/SRV/UAV formats. Loaded images are immutable.

use anyhow::{Context as _, Result};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::format::{mip_dimension, pitch, to_typeless};
use super::set_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextureKind {
    #[default]
    Texture2D,
    /// A 2D array of `array_size` slices.
    Texture2DArray,
    /// A cube (or cube array): `array_size` = 6 × cubes.
    TextureCube,
    Texture3D,
}

/// CPU texture contents in the form D3D11 takes them: tightly packed subresources, each array slice's mips largest
/// first (3D: one entry per mip holding every depth slice).
pub struct TextureData<'a> {
    pub format: DXGI_FORMAT,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub array_size: u32,
    pub mip_levels: u32,
    pub kind: TextureKind,
    pub subresources: Vec<&'a [u8]>,
}

impl<'a> TextureData<'a> {
    /// One tightly packed 2D image.
    pub fn single_2d(format: DXGI_FORMAT, width: u32, height: u32, pixels: &'a [u8]) -> TextureData<'a> {
        TextureData { format, width, height, depth: 1, array_size: 1, mip_levels: 1, kind: TextureKind::Texture2D, subresources: vec![pixels] }
    }

    /// Splits one contiguous blob (slice-major, mips inner) into subresources.
    pub fn from_contiguous(
        format: DXGI_FORMAT,
        kind: TextureKind,
        size: (u32, u32, u32),
        array_size: u32,
        mip_levels: u32,
        data: &'a [u8],
    ) -> Result<TextureData<'a>> {
        let (width, height, depth) = size;
        let mut subs = Vec::new();
        let mut offset = 0usize;
        let slices = if kind == TextureKind::Texture3D { 1 } else { array_size };
        for _ in 0..slices {
            for m in 0..mip_levels {
                let (_, slice, _) = pitch(format, mip_dimension(width, m), mip_dimension(height, m));
                let n = slice as usize * if kind == TextureKind::Texture3D { mip_dimension(depth, m) as usize } else { 1 };
                let part = data.get(offset..offset + n).with_context(|| format!("texture data too short: need {} bytes, have {}", offset + n, data.len()))?;
                subs.push(part);
                offset += n;
            }
        }
        Ok(TextureData { format, width, height, depth, array_size, mip_levels, kind, subresources: subs })
    }
}

/// How to make a GPU-written texture. A view format of `DXGI_FORMAT_UNKNOWN` skips that view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetDesc {
    pub texture_format: DXGI_FORMAT,
    pub width: u32,
    pub height: u32,
    pub rtv: DXGI_FORMAT,
    pub srv: DXGI_FORMAT,
    pub uav: DXGI_FORMAT,
    pub dsv: DXGI_FORMAT,
    pub kind: TextureKind,
    pub depth_or_array: u32,
    pub mip_levels: u32,
    pub misc: u32,
}

impl TargetDesc {
    pub fn new(texture_format: DXGI_FORMAT, width: u32, height: u32) -> TargetDesc {
        TargetDesc {
            texture_format,
            width,
            height,
            rtv: DXGI_FORMAT_UNKNOWN,
            srv: DXGI_FORMAT_UNKNOWN,
            uav: DXGI_FORMAT_UNKNOWN,
            dsv: DXGI_FORMAT_UNKNOWN,
            kind: TextureKind::Texture2D,
            depth_or_array: 1,
            mip_levels: 1,
            misc: 0,
        }
    }
}

/// A texture and the views the engine needs on it.
pub struct GpuTexture {
    pub resource: ID3D11Resource,
    pub srv: Option<ID3D11ShaderResourceView>,
    pub rtv: Option<ID3D11RenderTargetView>,
    pub uav: Option<ID3D11UnorderedAccessView>,
    pub dsv: Option<ID3D11DepthStencilView>,
    pub kind: TextureKind,
    pub width: u32,
    pub height: u32,
    pub depth_or_array: u32,
    pub mip_levels: u32,
}

impl GpuTexture {
    pub fn srv(&self) -> Result<&ID3D11ShaderResourceView> {
        self.srv.as_ref().context("texture has no SRV")
    }
    pub fn rtv(&self) -> Result<&ID3D11RenderTargetView> {
        self.rtv.as_ref().context("texture has no RTV")
    }
    pub fn uav(&self) -> Result<&ID3D11UnorderedAccessView> {
        self.uav.as_ref().context("texture has no UAV")
    }
    pub fn dsv(&self) -> Result<&ID3D11DepthStencilView> {
        self.dsv.as_ref().context("texture has no DSV")
    }

    /// Uploads `data` as an immutable texture with an SRV of `srv_format` (default: the data's own; pass the sRGB
    /// twin for colour).
    pub fn from_data(device: &ID3D11Device, data: &TextureData<'_>, srv_format: Option<DXGI_FORMAT>, name: &str) -> Result<GpuTexture> {
        let view = srv_format.unwrap_or(data.format);
        let storage = if view != data.format { to_typeless(data.format) } else { data.format };
        let slices = if data.kind == TextureKind::Texture3D { 1 } else { data.array_size };
        let mut init = Vec::with_capacity(data.subresources.len());
        let mut index = 0usize;
        for _ in 0..slices {
            for m in 0..data.mip_levels {
                let (row, slice, _) = pitch(data.format, mip_dimension(data.width, m), mip_dimension(data.height, m));
                let bytes = data.subresources.get(index).context("too few subresources")?;
                init.push(D3D11_SUBRESOURCE_DATA { pSysMem: bytes.as_ptr().cast(), SysMemPitch: row, SysMemSlicePitch: slice });
                index += 1;
            }
        }
        let resource: ID3D11Resource = if data.kind == TextureKind::Texture3D {
            let desc = D3D11_TEXTURE3D_DESC {
                Width: data.width,
                Height: data.height,
                Depth: data.depth,
                MipLevels: data.mip_levels,
                Format: storage,
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut t = None;
            // SAFETY: the descriptor matches `init`, whose pointers stay valid (borrowed from `data`) for the call.
            unsafe { device.CreateTexture3D(&desc, Some(init.as_ptr()), Some(&mut t)) }.context("CreateTexture3D")?;
            t.context("no texture")?.cast()?
        } else {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: data.width,
                Height: data.height,
                MipLevels: data.mip_levels,
                ArraySize: data.array_size,
                Format: storage,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: if data.kind == TextureKind::TextureCube { D3D11_RESOURCE_MISC_TEXTURECUBE.0 as u32 } else { 0 },
            };
            let mut t = None;
            // SAFETY: as above.
            unsafe { device.CreateTexture2D(&desc, Some(init.as_ptr()), Some(&mut t)) }.context("CreateTexture2D")?;
            t.context("no texture")?.cast()?
        };
        set_name(&resource, name);
        let depth_or_array = if data.kind == TextureKind::Texture3D { data.depth } else { data.array_size };
        let srv = create_srv(device, &resource, data.kind, view, data.mip_levels, if data.kind == TextureKind::Texture3D { 1 } else { data.array_size })?;
        Ok(GpuTexture {
            resource,
            srv: Some(srv),
            rtv: None,
            uav: None,
            dsv: None,
            kind: data.kind,
            width: data.width,
            height: data.height,
            depth_or_array,
            mip_levels: data.mip_levels,
        })
    }

    /// A GPU-written texture with the views `desc` asks for.
    pub fn target(device: &ID3D11Device, desc: &TargetDesc, name: &str) -> Result<GpuTexture> {
        let mut bind = 0;
        if desc.srv != DXGI_FORMAT_UNKNOWN {
            bind |= D3D11_BIND_SHADER_RESOURCE.0;
        }
        if desc.rtv != DXGI_FORMAT_UNKNOWN {
            bind |= D3D11_BIND_RENDER_TARGET.0;
        }
        if desc.uav != DXGI_FORMAT_UNKNOWN {
            bind |= D3D11_BIND_UNORDERED_ACCESS.0;
        }
        if desc.dsv != DXGI_FORMAT_UNKNOWN {
            bind |= D3D11_BIND_DEPTH_STENCIL.0;
        }
        let resource: ID3D11Resource = if desc.kind == TextureKind::Texture3D {
            let d = D3D11_TEXTURE3D_DESC {
                Width: desc.width,
                Height: desc.height,
                Depth: desc.depth_or_array,
                MipLevels: desc.mip_levels,
                Format: desc.texture_format,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: bind as u32,
                ..Default::default()
            };
            let mut t = None;
            // SAFETY: a valid descriptor; no initial data.
            unsafe { device.CreateTexture3D(&d, None, Some(&mut t)) }.with_context(|| format!("CreateTexture3D {name}"))?;
            t.context("no texture")?.cast()?
        } else {
            let cube = if desc.kind == TextureKind::TextureCube { D3D11_RESOURCE_MISC_TEXTURECUBE.0 as u32 } else { 0 };
            let d = D3D11_TEXTURE2D_DESC {
                Width: desc.width,
                Height: desc.height,
                MipLevels: desc.mip_levels,
                ArraySize: desc.depth_or_array,
                Format: desc.texture_format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: bind as u32,
                CPUAccessFlags: 0,
                MiscFlags: cube | desc.misc,
            };
            let mut t = None;
            // SAFETY: a valid descriptor; no initial data.
            unsafe { device.CreateTexture2D(&d, None, Some(&mut t)) }.with_context(|| format!("CreateTexture2D {name}"))?;
            t.context("no texture")?.cast()?
        };
        set_name(&resource, name);
        let srv = (desc.srv != DXGI_FORMAT_UNKNOWN)
            .then(|| create_srv(device, &resource, desc.kind, desc.srv, desc.mip_levels, desc.depth_or_array))
            .transpose()?;
        let rtv = (desc.rtv != DXGI_FORMAT_UNKNOWN).then(|| create_rtv(device, &resource, desc.kind, desc.rtv, desc.depth_or_array)).transpose()?;
        let uav = (desc.uav != DXGI_FORMAT_UNKNOWN).then(|| create_uav(device, &resource, desc.kind, desc.uav, desc.depth_or_array)).transpose()?;
        let dsv = (desc.dsv != DXGI_FORMAT_UNKNOWN).then(|| create_dsv(device, &resource, desc.dsv, 0)).transpose()?;
        Ok(GpuTexture {
            resource,
            srv,
            rtv,
            uav,
            dsv,
            kind: desc.kind,
            width: desc.width,
            height: desc.height,
            depth_or_array: desc.depth_or_array,
            mip_levels: desc.mip_levels,
        })
    }

    /// The texture as a cube *array* (ToolsGfx binds its one global probe as a TextureCubeArray, t51).
    pub fn cube_array_srv(&self, device: &ID3D11Device, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        let d = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D_SRV_DIMENSION_TEXTURECUBEARRAY,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCubeArray: D3D11_TEXCUBE_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: self.mip_levels,
                    First2DArrayFace: 0,
                    NumCubes: (self.depth_or_array / 6).max(1),
                },
            },
        };
        srv_with(device, &self.resource, &d)
    }

    /// An RTV of one slice of a 2D array (one sun-shadow cascade).
    pub fn slice_rtv(&self, device: &ID3D11Device, format: DXGI_FORMAT, slice: u32) -> Result<ID3D11RenderTargetView> {
        let d = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 } },
        };
        let mut v = None;
        // SAFETY: a valid descriptor over a live array texture.
        unsafe { device.CreateRenderTargetView(&self.resource, Some(&d), Some(&mut v)) }?;
        v.context("no RTV")
    }

    /// A read-only (depth and stencil) DSV, so the depth can be sampled while its stencil is tested.
    pub fn read_only_dsv(&self, device: &ID3D11Device, format: DXGI_FORMAT) -> Result<ID3D11DepthStencilView> {
        create_dsv(device, &self.resource, format, (D3D11_DSV_READ_ONLY_DEPTH.0 | D3D11_DSV_READ_ONLY_STENCIL.0) as u32)
    }
}

fn srv_with(device: &ID3D11Device, resource: &ID3D11Resource, d: &D3D11_SHADER_RESOURCE_VIEW_DESC) -> Result<ID3D11ShaderResourceView> {
    let mut v = None;
    // SAFETY: a valid descriptor over a live resource.
    unsafe { device.CreateShaderResourceView(resource, Some(d), Some(&mut v)) }?;
    v.context("no SRV")
}

fn create_srv(device: &ID3D11Device, resource: &ID3D11Resource, kind: TextureKind, format: DXGI_FORMAT, mips: u32, depth_or_array: u32) -> Result<ID3D11ShaderResourceView> {
    let (dimension, anon) = match kind {
        TextureKind::Texture3D => (
            D3D_SRV_DIMENSION_TEXTURE3D,
            D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture3D: D3D11_TEX3D_SRV { MostDetailedMip: 0, MipLevels: mips } },
        ),
        TextureKind::TextureCube if depth_or_array > 6 => (
            D3D_SRV_DIMENSION_TEXTURECUBEARRAY,
            D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCubeArray: D3D11_TEXCUBE_ARRAY_SRV { MostDetailedMip: 0, MipLevels: mips, First2DArrayFace: 0, NumCubes: depth_or_array / 6 },
            },
        ),
        TextureKind::TextureCube => {
            (D3D_SRV_DIMENSION_TEXTURECUBE, D3D11_SHADER_RESOURCE_VIEW_DESC_0 { TextureCube: D3D11_TEXCUBE_SRV { MostDetailedMip: 0, MipLevels: mips } })
        }
        TextureKind::Texture2DArray => (
            D3D_SRV_DIMENSION_TEXTURE2DARRAY,
            D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: mips, FirstArraySlice: 0, ArraySize: depth_or_array },
            },
        ),
        TextureKind::Texture2D => {
            (D3D_SRV_DIMENSION_TEXTURE2D, D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: mips } })
        }
    };
    srv_with(device, resource, &D3D11_SHADER_RESOURCE_VIEW_DESC { Format: format, ViewDimension: dimension, Anonymous: anon })
}

fn create_rtv(device: &ID3D11Device, resource: &ID3D11Resource, kind: TextureKind, format: DXGI_FORMAT, depth_or_array: u32) -> Result<ID3D11RenderTargetView> {
    let (dimension, anon) = if kind == TextureKind::Texture3D {
        (
            D3D11_RTV_DIMENSION_TEXTURE3D,
            D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture3D: D3D11_TEX3D_RTV { MipSlice: 0, FirstWSlice: 0, WSize: u32::MAX } },
        )
    } else if depth_or_array > 1 {
        (
            D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
            D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: D3D11_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: 0, ArraySize: depth_or_array } },
        )
    } else {
        (D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } })
    };
    let d = D3D11_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: dimension, Anonymous: anon };
    let mut v = None;
    // SAFETY: a valid descriptor over a live resource.
    unsafe { device.CreateRenderTargetView(resource, Some(&d), Some(&mut v)) }?;
    v.context("no RTV")
}

fn create_uav(device: &ID3D11Device, resource: &ID3D11Resource, kind: TextureKind, format: DXGI_FORMAT, depth_or_array: u32) -> Result<ID3D11UnorderedAccessView> {
    let (dimension, anon) = if kind == TextureKind::Texture3D {
        (
            D3D11_UAV_DIMENSION_TEXTURE3D,
            D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Texture3D: D3D11_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: u32::MAX } },
        )
    } else if depth_or_array > 1 {
        (
            D3D11_UAV_DIMENSION_TEXTURE2DARRAY,
            D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2DArray: D3D11_TEX2D_ARRAY_UAV { MipSlice: 0, FirstArraySlice: 0, ArraySize: depth_or_array } },
        )
    } else {
        (D3D11_UAV_DIMENSION_TEXTURE2D, D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_UAV { MipSlice: 0 } })
    };
    let d = D3D11_UNORDERED_ACCESS_VIEW_DESC { Format: format, ViewDimension: dimension, Anonymous: anon };
    let mut v = None;
    // SAFETY: a valid descriptor over a live resource.
    unsafe { device.CreateUnorderedAccessView(resource, Some(&d), Some(&mut v)) }?;
    v.context("no UAV")
}

fn create_dsv(device: &ID3D11Device, resource: &ID3D11Resource, format: DXGI_FORMAT, flags: u32) -> Result<ID3D11DepthStencilView> {
    let d = D3D11_DEPTH_STENCIL_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2D,
        Flags: flags,
        Anonymous: D3D11_DEPTH_STENCIL_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_DSV { MipSlice: 0 } },
    };
    let mut v = None;
    // SAFETY: a valid descriptor over a live depth texture.
    unsafe { device.CreateDepthStencilView(resource, Some(&d), Some(&mut v)) }?;
    v.context("no DSV")
}
