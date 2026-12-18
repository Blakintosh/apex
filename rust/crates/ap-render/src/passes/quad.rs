//! ToolsGfx's fullscreen passes: a 6-index quad through the generic vertex (positions already in clip space) with the
//! instance stream at slot 1; state as captured: blend off, depth/stencil off, cull none, scissor on, viewport = the
//! target (C# `FullscreenQuad`, `ComputePass`).

use anyhow::{Context as _, Result};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT;
use windows::Win32::Foundation::RECT;

use super::context::RenderContext;
use crate::gpu::GpuBuffer;
use crate::shaders::{GENERIC_STRIDE, ShaderBindings, Stage, VertexDecl};
use crate::states::{BLEND_REPLACE, DEPTH_DISABLED, RasterBits};

pub struct FullscreenQuad {
    vertices: GpuBuffer,
    indices: GpuBuffer,
    instances: GpuBuffer,
}

/// One generic vertex (44 bytes): position, colour, uv, normal, tangent, bones, weights.
fn vertex(out: &mut Vec<u8>, x: f32, y: f32, u: f32, v: f32) {
    for f in [x, y, 0.0] {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    out.extend_from_slice(&u.to_le_bytes());
    out.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(&0x007F_0000u32.to_le_bytes());
    out.extend_from_slice(&0x7F7F_0000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 12]);
}

impl FullscreenQuad {
    pub fn new(device: &ID3D11Device) -> Result<FullscreenQuad> {
        // Vertex order, winding and diagonal exactly as APE's quad (RenderDoc: VB 176 B, IB 3,0,2, 2,0,1).
        let mut vb = Vec::with_capacity(176);
        vertex(&mut vb, -1.0, -1.0, 0.0, 1.0);
        vertex(&mut vb, 1.0, -1.0, 1.0, 1.0);
        vertex(&mut vb, 1.0, 1.0, 1.0, 0.0);
        vertex(&mut vb, -1.0, 1.0, 0.0, 0.0);
        let ib: Vec<u8> = [3u16, 0, 2, 2, 0, 1].iter().flat_map(|i| i.to_le_bytes()).collect();
        // Stream 1 (per-instance INSTANCEID) = 0, 1, 2, … as APE's: StartInstanceLocation k reads id k into t30.
        let ids: Vec<u8> = (0u32..256).flat_map(u32::to_le_bytes).collect();
        Ok(FullscreenQuad {
            vertices: GpuBuffer::vertex(device, &vb, GENERIC_STRIDE as usize, "fullscreen quad VB")?,
            indices: GpuBuffer::index(device, &ib, 2, "fullscreen quad IB")?,
            instances: GpuBuffer::vertex(device, &ids, 4, "instance ids")?,
        })
    }

    /// The shared per-instance id stream (slot 1, stride 4).
    pub fn instance_ids(&self) -> &ID3D11Buffer {
        &self.instances.buffer
    }

    /// Draws one fullscreen pass into `rtvs` (`width`×`height`), then unbinds the pipeline's resources.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        rc: &RenderContext,
        pipeline: &ShaderBindings,
        rtvs: &[&ID3D11RenderTargetView],
        width: u32,
        height: u32,
        dsv: Option<&ID3D11DepthStencilView>,
        blend: u32,
        depth_stencil: u32,
        stencil_ref: u32,
    ) -> Result<()> {
        let ctx = &rc.context;
        let vs = pipeline.get(Stage::Vertex).context("fullscreen pipeline has no vertex shader")?;
        let layout = rc.layouts.get(&rc.device, VertexDecl::Generic, vs)?;
        let raster = rc.states.rasterizer(RasterBits::FULLSCREEN)?;
        let blend = rc.states.blend(&[blend])?;
        let depth = rc.states.depth_stencil(depth_stencil)?;
        let targets: Vec<Option<ID3D11RenderTargetView>> = rtvs.iter().map(|r| Some((*r).clone())).collect();
        // SAFETY: every object belongs to this device and outlives the calls.
        unsafe {
            ctx.IASetInputLayout(&layout);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let buffers = [Some(self.vertices.buffer.clone()), Some(self.instances.buffer.clone())];
            let strides = [GENERIC_STRIDE, 4];
            let offsets = [0u32, 0];
            ctx.IASetVertexBuffers(0, 2, Some(buffers.as_ptr()), Some(strides.as_ptr()), Some(offsets.as_ptr()));
            ctx.IASetIndexBuffer(&self.indices.buffer, DXGI_FORMAT_R16_UINT, 0);
            ctx.RSSetState(&raster);
            ctx.RSSetViewports(Some(&[viewport(width, height)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: 4096, bottom: 4096 }]));
            ctx.OMSetBlendState(&blend, Some(&[1.0; 4]), u32::MAX);
            ctx.OMSetDepthStencilState(&depth, stencil_ref);
            ctx.OMSetRenderTargets(Some(&targets), dsv);
        }
        pipeline.apply(ctx, None);
        // SAFETY: the pipeline and geometry are bound above.
        unsafe { ctx.DrawIndexed(6, 0, 0) };
        pipeline.unbind(ctx);
        // SAFETY: unbinding the targets.
        unsafe { ctx.OMSetRenderTargets(None, None) };
        Ok(())
    }

    /// [`FullscreenQuad::draw`] with the default fullscreen state (blend off, no depth, stencil ref 255).
    pub fn draw_plain(&self, rc: &RenderContext, pipeline: &ShaderBindings, rtvs: &[&ID3D11RenderTargetView], width: u32, height: u32) -> Result<()> {
        self.draw(rc, pipeline, rtvs, width, height, None, BLEND_REPLACE, DEPTH_DISABLED, 255)
    }
}

pub fn viewport(width: u32, height: u32) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width as f32, Height: height as f32, MinDepth: 0.0, MaxDepth: 1.0 }
}

/// Applies a compute pipeline's bindings, dispatches, and unbinds (so its outputs can be read next).
pub fn dispatch(ctx: &ID3D11DeviceContext, pipeline: &ShaderBindings, x: u32, y: u32, z: u32) {
    pipeline.apply(ctx, None);
    // SAFETY: the compute shader and its resources are bound.
    unsafe { ctx.Dispatch(x, y, z) };
    pipeline.unbind(ctx);
}

/// Groups to cover `width`×`height` with the shader's thread group (DL ⌈W/8⌉×⌈H/8⌉, light culling ⌈W/64⌉×⌈H/64⌉).
pub fn groups_for(pipeline: &ShaderBindings, width: u32, height: u32) -> (u32, u32) {
    let (tx, ty, _) = pipeline.get(Stage::Compute).map_or((1, 1, 1), |p| p.thread_group);
    (width.div_ceil(tx.max(1)), height.div_ceil(ty.max(1)))
}
