//! D3D11 buffers: constant (dynamic, map-discard), structured (SRV/UAV), vertex and index (C# `GpuBuffer`).

use anyhow::{Context as _, Result, bail};
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_BUFFER;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use super::set_name;

/// A buffer and the views it was made with.
pub struct GpuBuffer {
    pub buffer: ID3D11Buffer,
    pub srv: Option<ID3D11ShaderResourceView>,
    pub uav: Option<ID3D11UnorderedAccessView>,
    pub size: usize,
    pub stride: usize,
    dynamic: bool,
}

fn create(device: &ID3D11Device, desc: &D3D11_BUFFER_DESC, data: Option<&[u8]>) -> Result<ID3D11Buffer> {
    let init = data.map(|d| D3D11_SUBRESOURCE_DATA { pSysMem: d.as_ptr().cast(), SysMemPitch: 0, SysMemSlicePitch: 0 });
    let mut buffer = None;
    // SAFETY: the descriptor is valid; the initial data (when given) is at least ByteWidth long and outlives the call.
    unsafe { device.CreateBuffer(desc, init.as_ref().map(std::ptr::from_ref), Some(&mut buffer)) }.context("CreateBuffer")?;
    buffer.context("CreateBuffer returned nothing")
}

impl GpuBuffer {
    /// A dynamic constant buffer of `size` bytes (rounded up to 16).
    pub fn constant(device: &ID3D11Device, size: usize, name: &str) -> Result<GpuBuffer> {
        let aligned = (size + 15) & !15;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: aligned as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let buffer = create(device, &desc, None)?;
        set_name(&buffer, name);
        Ok(GpuBuffer { buffer, srv: None, uav: None, size: aligned, stride: 0, dynamic: true })
    }

    /// An immutable constant buffer holding `data` (zero-padded to a multiple of 16 bytes).
    pub fn immutable_constant(device: &ID3D11Device, data: &[u8], name: &str) -> Result<GpuBuffer> {
        let aligned = ((data.len() + 15) & !15).max(16);
        let mut init = vec![0u8; aligned];
        init[..data.len()].copy_from_slice(data);
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: aligned as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let buffer = create(device, &desc, Some(&init))?;
        set_name(&buffer, name);
        Ok(GpuBuffer { buffer, srv: None, uav: None, size: aligned, stride: 0, dynamic: false })
    }

    /// An immutable (or, with `uav`, GPU-writable) structured buffer with a full SRV, padded with zeros to whole
    /// elements.
    pub fn structured(device: &ID3D11Device, data: &[u8], stride: usize, uav: bool, name: &str) -> Result<GpuBuffer> {
        let size = data.len().max(stride).div_ceil(stride) * stride;
        let mut init = vec![0u8; size];
        init[..data.len()].copy_from_slice(data);
        let bind = D3D11_BIND_SHADER_RESOURCE.0 | if uav { D3D11_BIND_UNORDERED_ACCESS.0 } else { 0 };
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size as u32,
            Usage: if uav { D3D11_USAGE_DEFAULT } else { D3D11_USAGE_IMMUTABLE },
            BindFlags: bind as u32,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: stride as u32,
            ..Default::default()
        };
        let buffer = create(device, &desc, Some(&init))?;
        set_name(&buffer, name);
        let elements = (size / stride) as u32;
        let srv = buffer_srv(device, &buffer, elements)?;
        let uav = if uav {
            let d = D3D11_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
                Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D11_BUFFER_UAV { FirstElement: 0, NumElements: elements, Flags: 0 } },
            };
            let mut v = None;
            // SAFETY: a valid descriptor over a live buffer.
            unsafe { device.CreateUnorderedAccessView(&buffer, Some(&d), Some(&mut v)) }?;
            v
        } else {
            None
        };
        Ok(GpuBuffer { buffer, srv: Some(srv), uav, size, stride, dynamic: false })
    }

    /// A CPU-writable (map-discard) structured buffer of `elements` × `stride` bytes with a full SRV (t30).
    pub fn dynamic_structured(device: &ID3D11Device, stride: usize, elements: usize, name: &str) -> Result<GpuBuffer> {
        let size = stride * elements;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: stride as u32,
        };
        let buffer = create(device, &desc, None)?;
        set_name(&buffer, name);
        let srv = buffer_srv(device, &buffer, elements as u32)?;
        Ok(GpuBuffer { buffer, srv: Some(srv), uav: None, size, stride, dynamic: true })
    }

    /// An immutable vertex buffer from raw bytes.
    pub fn vertex(device: &ID3D11Device, data: &[u8], stride: usize, name: &str) -> Result<GpuBuffer> {
        Self::immutable(device, data, D3D11_BIND_VERTEX_BUFFER, stride, name)
    }

    /// An immutable index buffer from raw bytes (`index_size` 2 or 4).
    pub fn index(device: &ID3D11Device, data: &[u8], index_size: usize, name: &str) -> Result<GpuBuffer> {
        Self::immutable(device, data, D3D11_BIND_INDEX_BUFFER, index_size, name)
    }

    fn immutable(device: &ID3D11Device, data: &[u8], bind: D3D11_BIND_FLAG, stride: usize, name: &str) -> Result<GpuBuffer> {
        if data.is_empty() {
            bail!("{name}: an empty buffer");
        }
        let desc = D3D11_BUFFER_DESC { ByteWidth: data.len() as u32, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: bind.0 as u32, ..Default::default() };
        let buffer = create(device, &desc, Some(data))?;
        set_name(&buffer, name);
        Ok(GpuBuffer { buffer, srv: None, uav: None, size: data.len(), stride, dynamic: false })
    }

    /// Map-discard upload into a dynamic buffer; `data` may be shorter than the buffer (the rest is undefined).
    pub fn update(&self, context: &ID3D11DeviceContext, data: &[u8]) -> Result<()> {
        self.update_padded(context, data, None)
    }

    /// Map-discard upload of `data` at byte `offset`; every other byte of the buffer is written as zero.
    pub fn update_zero_padded(&self, context: &ID3D11DeviceContext, data: &[u8], offset: usize) -> Result<()> {
        self.update_padded(context, data, Some(offset))
    }

    fn update_padded(&self, context: &ID3D11DeviceContext, data: &[u8], zero_offset: Option<usize>) -> Result<()> {
        if !self.dynamic {
            bail!("update needs a dynamic buffer");
        }
        let offset = zero_offset.unwrap_or(0);
        if offset + data.len() > self.size {
            bail!("{} bytes at {offset} don't fit a {}-byte buffer", data.len(), self.size);
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a live dynamic buffer mapped for writing; every write stays within its `size` bytes; unmapped below.
        unsafe {
            context.Map(&self.buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            let dst = std::slice::from_raw_parts_mut(mapped.pData.cast::<u8>(), self.size);
            if zero_offset.is_some() {
                dst[..offset].fill(0);
                dst[offset + data.len()..].fill(0);
            }
            dst[offset..offset + data.len()].copy_from_slice(data);
            context.Unmap(&self.buffer, 0);
        }
        Ok(())
    }
}

fn buffer_srv(device: &ID3D11Device, buffer: &ID3D11Buffer, elements: u32) -> Result<ID3D11ShaderResourceView> {
    let d = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D11_SRV_DIMENSION_BUFFER,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D11_BUFFER_SRV { Anonymous1: D3D11_BUFFER_SRV_0 { FirstElement: 0 }, Anonymous2: D3D11_BUFFER_SRV_1 { NumElements: elements } },
        },
    };
    let mut srv = None;
    // SAFETY: a valid descriptor over a live structured buffer.
    unsafe { device.CreateShaderResourceView(buffer, Some(&d), Some(&mut srv)) }?;
    srv.context("CreateShaderResourceView returned nothing")
}

/// The bytes of a plain-old-data value (the engine's `#[repr(C)]` constant structs).
pub fn bytes_of<T: crate::constants::Pod>(value: &T) -> &[u8] {
    // SAFETY: `Pod` types are `#[repr(C)]`, made only of f32/u32/i32 fields with no padding, so every byte is
    // initialised; the slice borrows `value`.
    unsafe { std::slice::from_raw_parts(std::ptr::from_ref(value).cast::<u8>(), size_of::<T>()) }
}

/// The bytes of a slice of plain-old-data values.
pub fn bytes_of_slice<T: crate::constants::Pod>(values: &[T]) -> &[u8] {
    // SAFETY: as `bytes_of`, for `values.len()` contiguous elements.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), std::mem::size_of_val(values)) }
}
