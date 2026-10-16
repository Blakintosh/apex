//! D3D11 objects the renderer is built from: buffers, textures and their views, formats, and readback.

mod buffer;
pub mod format;
mod readback;
mod texture;

pub use buffer::{GpuBuffer, bytes_of, bytes_of_slice};
pub use readback::{ReadbackImage, read_subresource, to_rgba8, unpack_r11g11b10};
pub use texture::{GpuTexture, TargetDesc, TextureData, TextureKind};

use windows::Win32::Graphics::Direct3D::WKPDID_D3DDebugObjectName;
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceChild;
use windows::core::Interface;

/// Names a device object for graphics debuggers (RenderDoc, PIX). Best effort.
pub fn set_name(object: &impl Interface, name: &str) {
    if name.is_empty() {
        return;
    }
    if let Ok(child) = object.cast::<ID3D11DeviceChild>() {
        // SAFETY: the name bytes outlive the call, which copies them.
        unsafe { child.SetPrivateData(&WKPDID_D3DDebugObjectName, name.len() as u32, Some(name.as_ptr().cast())) }.ok();
    }
}
