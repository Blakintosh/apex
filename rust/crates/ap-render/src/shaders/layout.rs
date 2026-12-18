//! Input layouts per (vertex declaration, VS input signature), as `Gfx_VertexDecl_CreateInputLayout` builds them:
//! only the elements the VS reads are declared; strides stay fixed (C# `InputLayoutCache`, `VertexDecl`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;

use anyhow::{Context as _, Result, bail};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::program::{ShaderProgram, Stage};

/// ToolsGfx vertex declarations (`gVertDeclElems`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexDecl {
    /// The 44-byte `GfxGenericVertex` (stream 0) and the per-instance id (stream 1).
    Generic,
    ParticleSprite,
    ParticleCloud,
}

/// The generic vertex's stride.
pub const GENERIC_STRIDE: u32 = 44;

struct Element {
    slot: u32,
    offset: u32,
    format: DXGI_FORMAT,
    per_instance: bool,
}

fn element(decl: VertexDecl, semantic: &str, index: u32) -> Option<Element> {
    let e = |slot, offset, format, per_instance| Some(Element { slot, offset, format, per_instance });
    match (decl, semantic.to_ascii_uppercase().as_str(), index) {
        (VertexDecl::Generic, "POSITION", 0) => e(0, 0, DXGI_FORMAT_R32G32B32_FLOAT, false),
        (VertexDecl::Generic, "COLOR", 0) => e(0, 12, DXGI_FORMAT_R8G8B8A8_UNORM, false),
        (VertexDecl::Generic, "TEXCOORD", 0) => e(0, 16, DXGI_FORMAT_R32G32_FLOAT, false),
        (VertexDecl::Generic, "NORMAL", 0) => e(0, 24, DXGI_FORMAT_R8G8B8A8_SNORM, false),
        (VertexDecl::Generic, "TANGENT", 0) => e(0, 28, DXGI_FORMAT_R8G8B8A8_SNORM, false),
        (VertexDecl::Generic, "BLENDINDICES", 0) => e(0, 32, DXGI_FORMAT_R16G16B16A16_UINT, false),
        (VertexDecl::Generic, "BLENDWEIGHT", 0) => e(0, 40, DXGI_FORMAT_R8G8B8A8_UNORM, false),
        (VertexDecl::Generic, "INSTANCEID", 0) => e(1, 0, DXGI_FORMAT_R32_UINT, true),
        (VertexDecl::ParticleSprite, "POSITION", 0) => e(0, 0, DXGI_FORMAT_R32G32B32_FLOAT, true),
        (VertexDecl::ParticleSprite, "COLOR", 0) => e(0, 12, DXGI_FORMAT_R8G8B8A8_UNORM, true),
        (VertexDecl::ParticleSprite, "NORMAL", 0) => e(0, 16, DXGI_FORMAT_R8G8B8A8_SNORM, true),
        (VertexDecl::ParticleSprite, "TANGENT", 0) => e(0, 20, DXGI_FORMAT_R8G8B8A8_SNORM, true),
        (VertexDecl::ParticleSprite, "TEXCOORD", 0) => e(0, 24, DXGI_FORMAT_R32G32B32_UINT, true),
        (VertexDecl::ParticleSprite, "TEXCOORD", 1) => e(0, 36, DXGI_FORMAT_R32G32B32A32_FLOAT, true),
        (VertexDecl::ParticleSprite, "TEXCOORD", 2) => e(0, 52, DXGI_FORMAT_R16G16B16A16_UINT, true),
        (VertexDecl::ParticleCloud, "POSITION", 0) => e(0, 0, DXGI_FORMAT_R16G16B16A16_SNORM, true),
        _ => None,
    }
}

/// Input layouts of one device.
#[derive(Default)]
pub struct LayoutCache {
    cache: RefCell<HashMap<(VertexDecl, [u8; 16]), ID3D11InputLayout>>,
}

impl LayoutCache {
    pub fn get(&self, device: &ID3D11Device, decl: VertexDecl, vs: &ShaderProgram) -> Result<ID3D11InputLayout> {
        if vs.stage != Stage::Vertex {
            bail!("{} isn't a vertex shader", vs.name);
        }
        let key = (decl, vs.checksum);
        if let Some(l) = self.cache.borrow().get(&key) {
            return Ok(l.clone());
        }
        let mut names = Vec::new();
        let mut parts = Vec::new();
        for input in &vs.reflection.inputs {
            if input.system_value != 0 {
                continue; // SV_VertexID / SV_InstanceID are generated, not fetched.
            }
            let index = input.semantic_index.max(0) as u32;
            let e = element(decl, &input.semantic_name, index).with_context(|| {
                format!("Vertex shader is trying to access '{}{}' which is not part of the vert decl '{decl:?}'", input.semantic_name, index)
            })?;
            names.push(CString::new(input.semantic_name.clone()).context("semantic name")?);
            parts.push((index, e));
        }
        let mut descs: Vec<D3D11_INPUT_ELEMENT_DESC> = parts
            .iter()
            .zip(&names)
            .map(|((index, e), name)| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: *index,
                Format: e.format,
                InputSlot: e.slot,
                AlignedByteOffset: e.offset,
                InputSlotClass: if e.per_instance { D3D11_INPUT_PER_INSTANCE_DATA } else { D3D11_INPUT_PER_VERTEX_DATA },
                InstanceDataStepRate: u32::from(e.per_instance),
            })
            .collect();
        descs.sort_by_key(|d| (d.InputSlot, d.AlignedByteOffset));
        let mut layout = None;
        // SAFETY: the descriptors' name pointers live in `names` until after the call; the bytecode is the VS's own.
        unsafe { device.CreateInputLayout(&descs, &vs.bytecode, Some(&mut layout)) }.with_context(|| format!("input layout for {}", vs.name))?;
        let layout = layout.context("no input layout")?;
        self.cache.borrow_mut().insert(key, layout.clone());
        Ok(layout)
    }
}
