//! What the scene passes draw (C# `DrawItems`, `SceneDrawer`): items with a mesh range, per-object constants, bones,
//! and a material pass per preview technique; drawn the way ToolsGfx's scene lists are.

use std::rc::Rc;

use anyhow::Result;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY, D3D11_PRIMITIVE_TOPOLOGY_1_CONTROL_POINT_PATCHLIST, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16_UINT};

use super::context::{MAX_INSTANCES, RenderContext};
use super::quad::viewport;
use crate::constants::{ObjectConsts, names};
use crate::gpu::{GpuBuffer, bytes_of};
use crate::shaders::{GENERIC_STRIDE, ShaderBindings, ShaderProgram, VertexDecl};
use crate::states::RasterBits;

/// The material techniques the preview frame draws with (ToolsGfx technique slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Technique {
    /// "build shadowmap depth": the sun cascades.
    ShadowDepth,
    /// "gbuffer": RENDER_STAGE_LIT_DEFERRED_OPAQUE.
    Gbuffer,
    /// Emissive (and RENDER_STAGE_EMISSIVE_SKY): forward into the HDR buffer.
    Emissive,
    /// "lit": lit forward opaque.
    Lit,
    /// "oit": RENDER_STAGE_TRANSPARENT through the OIT fragment lists.
    Oit,
    /// "depth prepass" of a subsurface-scattering material (render class 4), before the G-buffer.
    SssPrepass,
    /// "depth prepass" of a lit-forward opaque material (render class 3): its "forward opaque" state writes no depth.
    LitPrepass,
    /// "lit" of a subsurface-scattering material, after deferred lighting, followed by the SSS blur.
    Sss,
    /// "gbuffer" of a deferred decal (render class 6), over the finished opaque G-buffer.
    GbufferDecal,
    /// "lit" of a forward decal (render class 7), after deferred lighting.
    LitDecal,
}

impl Technique {
    pub const COUNT: usize = 10;
}

/// A mesh's buffers: the 44-byte generic vertex stream (slot 0) and 16-bit indices.
pub struct MeshGeometry {
    pub vertex_buffer: GpuBuffer,
    pub index_buffer: GpuBuffer,
    pub index_format: DXGI_FORMAT,
    pub decl: VertexDecl,
}

/// DrawIndexedInstanced's arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DrawRange {
    pub index_count: u32,
    pub start_index: u32,
    pub base_vertex: i32,
}

/// A material's own render state, compiled from the techsetdef `State`.
#[derive(Clone)]
pub struct MaterialState {
    pub blend: ID3D11BlendState,
    pub depth_stencil: ID3D11DepthStencilState,
    pub rasterizer: ID3D11RasterizerState,
    pub stencil_ref: u32,
}

/// One technique of a material, ready to draw: its programs with the material's `$Globals`, textures and samplers
/// bound by name. Code resources are added by the pass.
pub struct MaterialPass {
    pub vertex_shader: Rc<ShaderProgram>,
    pub pixel_shader: Option<Rc<ShaderProgram>>,
    pub bindings: ShaderBindings,
    pub state: Option<MaterialState>,
    /// The images it binds (kept so the device's image cache shares them while any pass uses them).
    pub textures: Vec<Rc<crate::gpu::GpuTexture>>,
    /// A stage reads cb9 `time`: the pass changes from frame to frame (water, scrolling emissives).
    pub reads_scene_time: bool,
    pub primitive: Primitive,
    /// Why it draws with a stand-in technique instead of the material's own.
    pub note: Option<String>,
}

/// How a pass's indices are assembled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primitive {
    Triangles,
    /// Patches of this many control points, for a hull shader.
    Patches(u32),
}

impl Primitive {
    pub fn topology(self) -> D3D_PRIMITIVE_TOPOLOGY {
        match self {
            Primitive::Triangles => D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            Primitive::Patches(n) => D3D_PRIMITIVE_TOPOLOGY(D3D11_PRIMITIVE_TOPOLOGY_1_CONTROL_POINT_PATCHLIST.0 + n.clamp(1, 32) as i32 - 1),
        }
    }
}

/// A technique per preview stage (`None` where the material doesn't draw).
pub type PassSet = [Option<Rc<MaterialPass>>; Technique::COUNT];

/// One draw of the frame.
#[derive(Clone)]
pub struct DrawItem {
    pub mesh: Rc<MeshGeometry>,
    pub range: DrawRange,
    /// t30 per-object constants (world, flags, sortDepth).
    pub object: ObjectConsts,
    /// b11 skinning matrices; `None` = zeros (rigid, bind pose).
    pub bones: Option<Rc<[u8]>>,
    pub passes: Rc<PassSet>,
    /// Drawn by the main-view stages.
    pub main: bool,
    /// Bit i: drawn into sun cascade i.
    pub shadow_mask: u32,
    /// Per-cascade ranges when the cascade draws another LOD.
    pub shadow_ranges: [Option<DrawRange>; 3],
}

impl DrawItem {
    pub fn pass(&self, technique: Technique) -> Option<&Rc<MaterialPass>> {
        let allowed = if technique == Technique::ShadowDepth { self.shadow_mask != 0 } else { self.main };
        if !allowed {
            return None;
        }
        self.passes[technique as usize].as_ref()
    }

    pub fn shadow_range(&self, cascade: usize) -> Option<DrawRange> {
        self.shadow_ranges.get(cascade).copied().flatten()
    }
}

/// True when some item draws with `technique`.
pub fn draws(items: &[DrawItem], technique: Technique) -> bool {
    items.iter().any(|i| i.pass(technique).is_some())
}

/// A scene stage's fixed-function state (as captured) where the technique doesn't set its own.
#[derive(Clone, Copy, Debug)]
pub struct StageState {
    pub blend: u32,
    pub depth_stencil: u32,
    pub stencil_ref: u32,
    pub raster: RasterBits,
    pub render_targets: usize,
}

/// Adds a pass's code resources to a pipeline.
pub type BindFn<'a> = &'a dyn Fn(&ShaderBindings) -> Result<()>;

/// One scene pass's targets and the code resources it adds.
pub struct ScenePass<'a> {
    pub technique: Technique,
    pub scene_cb: &'a GpuBuffer,
    pub rtvs: &'a [&'a ID3D11RenderTargetView],
    pub dsv: Option<&'a ID3D11DepthStencilView>,
    pub size: (u32, u32),
    pub stage: StageState,
    pub bind: Option<BindFn<'a>>,
    /// A sun cascade (its mask and ranges apply), or `None` for the main view.
    pub cascade: Option<usize>,
}

/// Draws every item that has the pass's technique, as ToolsGfx's scene lists do: instance data for every draw goes to
/// t30 first (draw i uses StartInstanceLocation i + 1), b9/b10/b11 and the dummy GPU-skin textures are bound by name,
/// then the technique's own resources. Code resources are assigned once per pass to each distinct pipeline and
/// unbound at the end of the pass; state and IA calls that would repeat the previous draw's are skipped. Returns the
/// number of draws.
pub fn draw_items(rc: &RenderContext, items: &[DrawItem], pass: &ScenePass<'_>) -> Result<usize> {
    let drawable: Vec<(&DrawItem, &Rc<MaterialPass>)> = items
        .iter()
        .filter(|i| pass.cascade.is_none_or(|c| i.shadow_mask & (1 << c) != 0))
        .filter_map(|i| i.pass(pass.technique).map(|p| (i, p)))
        .collect();
    // The instance buffer holds MAX_INSTANCES - 1 draws: a longer list goes in several runs of the same pass, one upload
    // each (the targets and the depth buffer are not cleared in between, so the result is the one pass).
    let mut drawn = 0;
    for run in drawable.chunks(MAX_INSTANCES - 1) {
        drawn += draw_run(rc, run, pass)?;
    }
    Ok(drawn)
}

fn draw_run(rc: &RenderContext, drawable: &[(&DrawItem, &Rc<MaterialPass>)], pass: &ScenePass<'_>) -> Result<usize> {
    let ctx = &rc.context;
    let any_skinned = drawable.iter().any(|(i, _)| i.bones.is_some());
    let objects: Vec<ObjectConsts> = drawable.iter().map(|(i, _)| i.object).collect();
    rc.upload_instances(&objects)?;
    rc.begin_scene_pass();

    let targets: Vec<Option<ID3D11RenderTargetView>> = pass.rtvs.iter().map(|r| Some((*r).clone())).collect();
    // SAFETY: the targets belong to this device.
    unsafe {
        ctx.OMSetRenderTargets(Some(&targets), pass.dsv);
        ctx.RSSetViewports(Some(&[viewport(pass.size.0, pass.size.1)]));
        ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: 4096, bottom: 4096 }]));
        ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }

    // Code resources: the same for every draw of the pass, so assigned once per pipeline.
    let pipelines = assign_code_resources(rc, drawable, pass)?;

    // b11 is zeros but for a skinned item, which binds its uploaded bones. APE draws a posed model non-instanced from
    // its own cb10 (hasBones = 1) and cb11 (the dual-quaternion skinning reads hasBones from cb10 only), so skinned
    // items take instance id 0 and their object constants go to b10, which is back to identity afterwards.
    let stage_blend = rc.states.blend(&vec![pass.stage.blend; pass.stage.render_targets.max(1)])?;
    let mut object_dirty = false;
    let mut applied: Option<&ShaderBindings> = None;
    let mut last: (usize, usize, u32, usize, usize, usize) = (0, 0, u32::MAX, 0, 0, 0);
    let mut topology = Primitive::Triangles;
    for (i, (item, mp)) in drawable.iter().enumerate() {
        let b = &mp.bindings;
        let skinned = item.bones.is_some();
        if any_skinned {
            let cb = match &item.bones {
                Some(bones) => rc.bones_for(bones)?,
                None => rc.bones_cb.buffer.clone(),
            };
            b.try_set_constant_buffer(names::BONES, Some(&cb))?;
        }
        if skinned {
            rc.object_cb.update(ctx, bytes_of(&item.object))?;
            object_dirty = true;
        } else if object_dirty {
            rc.object_cb.update(ctx, bytes_of(&ObjectConsts::IDENTITY))?;
            object_dirty = false;
        }
        let (blend, depth, stencil_ref, raster) = match &mp.state {
            Some(s) => (s.blend.clone(), s.depth_stencil.clone(), s.stencil_ref, s.rasterizer.clone()),
            None => (stage_blend.clone(), rc.states.depth_stencil(pass.stage.depth_stencil)?, pass.stage.stencil_ref, rc.states.rasterizer(pass.stage.raster)?),
        };
        let layout = rc.layouts.get(&rc.device, item.mesh.decl, &mp.vertex_shader)?;
        let key = (ptr(&blend), ptr(&depth), stencil_ref, ptr(&raster), ptr(&layout), Rc::as_ptr(&item.mesh) as usize);
        // SAFETY: every object belongs to this device and outlives the calls.
        unsafe {
            if key.0 != last.0 {
                ctx.OMSetBlendState(&blend, Some(&[1.0; 4]), u32::MAX);
            }
            if key.1 != last.1 || key.2 != last.2 {
                ctx.OMSetDepthStencilState(&depth, stencil_ref);
            }
            if key.3 != last.3 {
                ctx.RSSetState(&raster);
            }
            if key.4 != last.4 {
                ctx.IASetInputLayout(&layout);
            }
            if key.5 != last.5 {
                let mesh = &item.mesh;
                let buffers = [Some(mesh.vertex_buffer.buffer.clone()), Some(rc.quad.instance_ids().clone())];
                let strides = [GENERIC_STRIDE, 4];
                let offsets = [0u32, 0];
                ctx.IASetVertexBuffers(0, 2, Some(buffers.as_ptr()), Some(strides.as_ptr()), Some(offsets.as_ptr()));
                ctx.IASetIndexBuffer(&mesh.index_buffer.buffer, mesh.index_format, 0);
            }
        }
        last = key;
        if mp.primitive != topology {
            topology = mp.primitive;
            // SAFETY: a plain IA state change.
            unsafe { ctx.IASetPrimitiveTopology(topology.topology()) };
        }
        // Sets (or clears) the hull and domain stages with the rest.
        b.apply(ctx, applied);
        applied = Some(b);
        let range = pass.cascade.and_then(|c| item.shadow_range(c)).unwrap_or(item.range);
        let instance = if skinned { 0 } else { i as u32 + 1 };
        // SAFETY: pipeline, state and geometry are bound above.
        unsafe { ctx.DrawIndexedInstanced(range.index_count, 1, range.start_index, range.base_vertex, instance) };
    }
    if object_dirty {
        rc.object_cb.update(ctx, bytes_of(&ObjectConsts::IDENTITY))?;
    }
    for b in pipelines {
        b.unbind(ctx);
    }
    // SAFETY: unbinding the targets; clearing the tessellation stages so draws that set only VS/PS (the overlay) don't
    // run through them.
    unsafe {
        ctx.OMSetRenderTargets(None, None);
        if drawable.iter().any(|(_, p)| p.primitive != Primitive::Triangles) {
            ctx.HSSetShader(None, None);
            ctx.DSSetShader(None, None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
    }
    Ok(drawable.len())
}

fn assign_code_resources<'b>(rc: &RenderContext, drawable: &[(&'b DrawItem, &'b Rc<MaterialPass>)], pass: &ScenePass<'_>) -> Result<Vec<&'b ShaderBindings>> {
    let mut pipelines: Vec<&ShaderBindings> = Vec::new();
    for (_, p) in drawable {
        let b = &p.bindings;
        if pipelines.iter().any(|x| std::ptr::eq(*x, b)) {
            continue;
        }
        pipelines.push(b);
        b.try_set_constant_buffer(names::SCENE, Some(&pass.scene_cb.buffer))?;
        b.try_set_constant_buffer(names::OBJECT, Some(&rc.object_cb.buffer))?;
        b.try_set_constant_buffer(names::BONES, Some(&rc.bones_cb.buffer))?;
        b.try_set_constant_buffer(names::PREVIEW, Some(&rc.preview_cb.buffer))?;
        b.try_set_resource("gObjectInstanceData", rc.instance_data.srv.as_ref())?;
        b.try_set_resource("gpuSkinBase", rc.gpu_skin_base.srv.as_ref())?;
        b.try_set_resource("gpuSkinQuat", rc.gpu_skin_quat.srv.as_ref())?;
        b.try_set_resource("gpuSkinPos", rc.gpu_skin_pos.srv.as_ref())?;
        if let Some(bind) = pass.bind {
            bind(b)?;
        }
    }
    Ok(pipelines)
}

fn ptr<T: windows::core::Interface>(o: &T) -> usize {
    o.as_raw() as usize
}

/// The default index format of preview meshes.
pub const INDEX_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16_UINT;
