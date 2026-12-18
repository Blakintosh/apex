//! Model-space lines and joint markers drawn over a finished frame (C# `LineOverlayPass`): projected on the CPU with
//! the view's `wldToClp`, segments clipped at the near plane and widened into screen quads; a pass-through shader. Not
//! APE's: a preview aid (skeletons without geometry, the Joints chip).

use std::cell::RefCell;
use std::ffi::CString;

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT;
use windows::core::PCSTR;

use super::quad::viewport;
use crate::constants::M4;
use crate::scene::matrix::{V3, transform4};
use crate::shaders::compile_inline;

const SOURCE: &str = "struct V { float4 pos : POSITION; float4 col : COLOR; };
struct P { float4 pos : SV_Position; float4 col : COLOR; };
P vs(V v) { P p; p.pos = v.pos; p.col = v.col; return p; }
float4 ps(P p) : SV_Target { return p.col; }";

pub const LINE_COLOR: [f32; 4] = [1.0, 0.78, 0.2, 0.9];
pub const JOINT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 0.95];

pub struct LineOverlayPass {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    blend: ID3D11BlendState,
    depth: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
    vb: RefCell<Option<(ID3D11Buffer, usize)>>,
}

impl LineOverlayPass {
    pub fn new(device: &ID3D11Device) -> Result<LineOverlayPass> {
        let vs_code = compile_inline(SOURCE, "vs", "vs_5_0")?;
        let ps_code = compile_inline(SOURCE, "ps", "ps_5_0")?;
        let (pos, col) = (CString::new("POSITION")?, CString::new("COLOR")?);
        let elements = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(pos.as_ptr().cast()),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(col.as_ptr().cast()),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_SRC_ALPHA,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ZERO,
            DestBlendAlpha: D3D11_BLEND_ONE,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: 7,
        };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO, DepthFunc: D3D11_COMPARISON_ALWAYS, ..Default::default() };
        let raster_desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
        let (mut vs, mut ps, mut layout, mut blend, mut depth, mut raster) = (None, None, None, None, None, None);
        // SAFETY: valid bytecode and descriptors; the semantic names outlive the calls.
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            device.CreateInputLayout(&elements, &vs_code, Some(&mut layout))?;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(LineOverlayPass {
            vs: vs.context("vs")?,
            ps: ps.context("ps")?,
            layout: layout.context("layout")?,
            blend: blend.context("blend")?,
            depth: depth.context("depth")?,
            raster: raster.context("raster")?,
            vb: RefCell::new(None),
        })
    }

    /// Draws `segments` (two model-space points each) and `joints` into `output` with the view's `world_to_clip`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        output: &ID3D11RenderTargetView,
        size: (u32, u32),
        world_to_clip: &M4,
        segments: &[V3],
        joints: &[V3],
    ) -> Result<()> {
        let verts = build(size, world_to_clip, segments, joints, 1.5, 2.5);
        if verts.is_empty() {
            return Ok(());
        }
        let bytes: Vec<u8> = verts.iter().flat_map(|v| v.iter().flat_map(|f| f.to_le_bytes())).collect();
        let mut vb = self.vb.borrow_mut();
        if vb.as_ref().is_none_or(|(_, cap)| *cap < bytes.len()) {
            let cap = bytes.len().max(1024 * 32) * 2;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: cap as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut b = None;
            // SAFETY: a valid descriptor.
            unsafe { device.CreateBuffer(&desc, None, Some(&mut b)) }?;
            *vb = Some((b.context("overlay VB")?, cap));
        }
        let Some((buffer, _)) = vb.as_ref() else { return Ok(()) };
        // SAFETY: the mapped buffer is at least `bytes.len()` long; every object belongs to this device.
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.pData.cast::<u8>(), bytes.len());
            ctx.Unmap(buffer, 0);
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let buffers = [Some(buffer.clone())];
            ctx.IASetVertexBuffers(0, 1, Some(buffers.as_ptr()), Some([32u32].as_ptr()), Some([0u32].as_ptr()));
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[viewport(size.0, size.1)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }]));
            ctx.OMSetBlendState(&self.blend, None, u32::MAX);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.OMSetRenderTargets(Some(&[Some(output.clone())]), None);
            ctx.Draw(verts.len() as u32, 0);
            ctx.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

/// The overlay's triangles: (clip position, colour) per vertex.
pub fn build(size: (u32, u32), wtc: &M4, segments: &[V3], joints: &[V3], thickness: f32, joint_px: f32) -> Vec<[f32; 8]> {
    let mut out = Vec::new();
    let px = [2.0 / size.0.max(1) as f32, 2.0 / size.1.max(1) as f32];
    let mut quad = |a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2], col: [f32; 4]| {
        for p in [a, b, c, a, c, d] {
            out.push([p[0], p[1], 0.0, 1.0, col[0], col[1], col[2], col[3]]);
        }
    };
    const NEAR: f32 = 0.5;
    for pair in segments.as_chunks::<2>().0 {
        let mut a = transform4([pair[0][0], pair[0][1], pair[0][2], 1.0], wtc);
        let mut b = transform4([pair[1][0], pair[1][1], pair[1][2], 1.0], wtc);
        if a[3] < NEAR && b[3] < NEAR {
            continue;
        }
        let lerp = |x: [f32; 4], y: [f32; 4], t: f32| std::array::from_fn::<f32, 4, _>(|i| x[i] + (y[i] - x[i]) * t);
        if a[3] < NEAR {
            a = lerp(a, b, (NEAR - a[3]) / (b[3] - a[3]));
        } else if b[3] < NEAR {
            b = lerp(b, a, (NEAR - b[3]) / (a[3] - b[3]));
        }
        let (sa, sb) = ([a[0] / a[3], a[1] / a[3]], [b[0] / b[3], b[1] / b[3]]);
        let dir = [(sb[0] - sa[0]) / px[0], (sb[1] - sa[1]) / px[1]];
        let len2 = dir[0] * dir[0] + dir[1] * dir[1];
        if len2 < 1e-8 {
            continue;
        }
        let len = len2.sqrt();
        let n = [-dir[1] / len * thickness * 0.5 * px[0], dir[0] / len * thickness * 0.5 * px[1]];
        quad([sa[0] + n[0], sa[1] + n[1]], [sa[0] - n[0], sa[1] - n[1]], [sb[0] - n[0], sb[1] - n[1]], [sb[0] + n[0], sb[1] + n[1]], LINE_COLOR);
    }
    for j in joints {
        let c = transform4([j[0], j[1], j[2], 1.0], wtc);
        if c[3] < NEAR {
            continue;
        }
        let s = [c[0] / c[3], c[1] / c[3]];
        let (dx, dy) = (joint_px * px[0], joint_px * px[1]);
        quad([s[0] - dx, s[1] - dy], [s[0] + dx, s[1] - dy], [s[0] + dx, s[1] + dy], [s[0] - dx, s[1] + dy], JOINT_COLOR);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: M4 = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];
    /// `w` = the point's z, as a perspective projection has it.
    const W_IS_Z: M4 = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 1.], [0., 0., 0., 0.]];

    fn xs(v: &[[f32; 8]]) -> Vec<f32> {
        v.iter().map(|p| p[0]).collect()
    }

    fn ys(v: &[[f32; 8]]) -> Vec<f32> {
        v.iter().map(|p| p[1]).collect()
    }

    #[test]
    fn ap_rnd_19_a_segment_becomes_one_screen_quad_of_two_triangles_in_the_line_colour() {
        // 100x100 pixels: one pixel is 0.02 of clip space; 2 px thick is 0.01 either side of the line... half of it.
        let v = build((100, 100), &IDENTITY, &[[-0.5, 0., 0.], [0.5, 0., 0.]], &[], 2.0, 2.5);
        assert_eq!(v.len(), 6);
        assert!(v.iter().all(|p| p[4..] == LINE_COLOR && p[2] == 0.0 && p[3] == 1.0));
        assert!(xs(&v).iter().all(|x| x.abs() == 0.5), "{:?}", xs(&v));
        assert!(ys(&v).iter().all(|y| (y.abs() - 0.02).abs() < 1e-6), "{:?}", ys(&v));
    }

    #[test]
    fn ap_rnd_19_a_joint_is_a_square_of_the_marker_size_and_a_degenerate_segment_is_dropped() {
        let v = build((200, 100), &IDENTITY, &[[0.1, 0.1, 0.], [0.1, 0.1, 0.]], &[[0., 0., 0.]], 1.5, 5.0);
        // The zero-length segment draws nothing; the joint is 5 px each way: 0.05 wide, 0.1 tall in clip space.
        assert_eq!(v.len(), 6);
        assert!(v.iter().all(|p| p[4..] == JOINT_COLOR));
        assert!(xs(&v).iter().all(|x| (x.abs() - 0.05).abs() < 1e-6));
        assert!(ys(&v).iter().all(|y| (y.abs() - 0.1).abs() < 1e-6));
    }

    #[test]
    fn ap_rnd_19_what_is_behind_the_near_plane_is_dropped_and_a_crossing_segment_is_clipped_to_it() {
        // Both ends behind the camera (w < 0.5), and a joint behind it: nothing.
        let behind = build((100, 100), &W_IS_Z, &[[0., 1., 0.1], [0., 2., 0.2]], &[[0., 0., 0.2]], 2.0, 2.5);
        assert!(behind.is_empty());
        // One end at z=0 (behind), one at z=2: the near end is cut where w = 0.5 (a quarter of the way), where y = 1,
        // so on screen y = 1 / 0.5 = 2, and the far end is at 1 / 2.
        let v = build((100, 100), &W_IS_Z, &[[0., 1., 0.], [0., 1., 2.]], &[], 2.0, 2.5);
        assert_eq!(v.len(), 6);
        let mut y = ys(&v);
        y.sort_by(f32::total_cmp);
        assert!((y[0] - 0.5).abs() < 0.03 && (y[5] - 2.0).abs() < 0.03, "{y:?}");
    }

    #[test]
    fn ap_rnd_19_nothing_to_draw_builds_nothing() {
        assert!(build((64, 64), &IDENTITY, &[], &[], 1.5, 2.5).is_empty());
        // An odd trailing point has no partner.
        assert!(build((64, 64), &IDENTITY, &[[0., 0., 0.]], &[], 1.5, 2.5).is_empty());
    }
}
