//! What every pass of a device shares (C# `RenderContext`): state, layout and program caches, the fullscreen quad,
//! the engine constant buffers (b9 scene, b10 object, b11 bones, b13 post-FX) and Apex's preview state, the per-pass
//! instance buffer (t30)
//! and ToolsGfx's default code textures. One per device ([`viewport::Gpu::shared`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use ap_render_data::shaders::ShaderCache;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::quad::FullscreenQuad;
use crate::constants::{BONES_SIZE, ObjectConsts, PostFxConsts, PreviewConsts, SceneConsts};
use crate::gpu::{GpuBuffer, GpuTexture, TextureData, bytes_of, bytes_of_slice};
use crate::shaders::{CodeShader, LayoutCache, ProgramCache, ShaderProgram};
use crate::states::StateFactory;

/// t30 holds this many instances (elements 1..n of a pass; 0 is never referenced).
pub const MAX_INSTANCES: usize = 256;

pub struct RenderContext {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub states: StateFactory,
    pub layouts: LayoutCache,
    pub programs: ProgramCache,
    pub shader_cache: Arc<ShaderCache>,
    pub quad: FullscreenQuad,
    /// b9 of the main view.
    pub scene_cb: GpuBuffer,
    /// b9 of a sun-shadow cascade.
    pub shadow_scene_cb: GpuBuffer,
    /// b9 re-uploaded for passes into smaller targets (ToolsGfx rewrites `renderTargetSize` per target).
    pub target_scene_cb: GpuBuffer,
    /// b10 of scene draws: identity world, zeros (per-object data goes through t30).
    pub object_cb: GpuBuffer,
    /// b10 of post-FX and compute passes.
    pub post_object_cb: GpuBuffer,
    /// b11 of draws without bones: zeros.
    pub bones_cb: GpuBuffer,
    pub post_fx_cb: GpuBuffer,
    /// `ApexPreviewConstBuffer`, bound by name to every scene draw that reads it.
    pub preview_cb: GpuBuffer,
    /// `gObjectInstanceData` t30.
    pub instance_data: GpuBuffer,
    pub gpu_skin_base: GpuTexture,
    pub gpu_skin_quat: GpuTexture,
    pub gpu_skin_pos: GpuTexture,
    pub black: GpuTexture,
    pub white: GpuTexture,
    scene: Cell<SceneConsts>,
    preview: Cell<Option<PreviewConsts>>,
    bone_pool: RefCell<Vec<GpuBuffer>>,
    bones_uploaded: RefCell<HashMap<usize, usize>>,
    in_frame: Cell<bool>,
}

fn solid(device: &ID3D11Device, format: DXGI_FORMAT, texel: &[u8], name: &str) -> Result<GpuTexture> {
    GpuTexture::from_data(device, &TextureData::single_2d(format, 1, 1, texel), None, name)
}

impl RenderContext {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, shader_cache: Arc<ShaderCache>) -> Result<RenderContext> {
        let d = device;
        let object_cb = GpuBuffer::constant(d, size_of::<ObjectConsts>(), "cb10 scene object")?;
        object_cb.update(context, bytes_of(&ObjectConsts::IDENTITY))?;
        let post_object_cb = GpuBuffer::constant(d, size_of::<ObjectConsts>(), "cb10 post")?;
        post_object_cb.update(context, bytes_of(&ObjectConsts::for_post_fx()))?;
        let post_fx_cb = GpuBuffer::constant(d, size_of::<PostFxConsts>(), "cb13 postfx")?;
        post_fx_cb.update(context, bytes_of(&PostFxConsts::preview_defaults()))?;
        let preview_cb = GpuBuffer::constant(d, size_of::<PreviewConsts>(), "ApexPreviewConstBuffer")?;
        preview_cb.update(context, bytes_of(&PreviewConsts::default()))?;
        let instance_data = GpuBuffer::dynamic_structured(d, size_of::<ObjectConsts>(), MAX_INSTANCES, "t30 gObjectInstanceData")?;
        instance_data.update_zero_padded(context, &[], 0)?;
        Ok(RenderContext {
            device: d.clone(),
            context: context.clone(),
            states: StateFactory::new(d),
            layouts: LayoutCache::default(),
            programs: ProgramCache::default(),
            shader_cache,
            quad: FullscreenQuad::new(d)?,
            scene_cb: GpuBuffer::constant(d, size_of::<SceneConsts>(), "cb9 scene")?,
            shadow_scene_cb: GpuBuffer::constant(d, size_of::<SceneConsts>(), "cb9 sun shadow view")?,
            target_scene_cb: GpuBuffer::constant(d, size_of::<SceneConsts>(), "cb9 per render target")?,
            object_cb,
            post_object_cb,
            bones_cb: GpuBuffer::immutable_constant(d, &vec![0u8; BONES_SIZE], "cb11 zero bones")?,
            post_fx_cb,
            preview_cb,
            instance_data,
            gpu_skin_base: solid(d, DXGI_FORMAT_R32G32B32A32_FLOAT, &[0; 16], "gpuSkinBase")?,
            gpu_skin_quat: solid(d, DXGI_FORMAT_R10G10B10A2_UNORM, &[0; 4], "gpuSkinQuat")?,
            gpu_skin_pos: solid(d, DXGI_FORMAT_R16G16B16A16_FLOAT, &[0; 8], "gpuSkinPos")?,
            black: solid(d, DXGI_FORMAT_R8G8B8A8_UNORM, &[0, 0, 0, 0], "$black")?,
            white: solid(d, DXGI_FORMAT_R8G8B8A8_UNORM, &[255; 4], "$white")?,
            scene: Cell::new(SceneConsts::default()),
            preview: Cell::new(Some(PreviewConsts::default())),
            bone_pool: RefCell::new(Vec::new()),
            bones_uploaded: RefCell::new(HashMap::new()),
            in_frame: Cell::new(false),
        })
    }

    /// A code shader of the install's cache, made on first use.
    pub fn code_shader(&self, shader: CodeShader) -> Result<Rc<ShaderProgram>> {
        let key = shader.key();
        let name = format!("code:{key}");
        self.programs.get_or_create(&self.device, &name, || {
            let binary = self.shader_cache.load(&key).with_context(|| format!("code shader {key}"))?;
            Ok(binary.dxbc.clone())
        })
    }

    /// The main view's b9 of the current frame.
    pub fn scene(&self) -> SceneConsts {
        self.scene.get()
    }

    pub fn upload_scene(&self, scene: &SceneConsts) -> Result<()> {
        self.scene.set(*scene);
        self.scene_cb.update(&self.context, bytes_of(scene))
    }

    /// Uploads the preview state when it changed.
    pub fn upload_preview(&self, preview: &PreviewConsts) -> Result<()> {
        if self.preview.get() != Some(*preview) {
            self.preview_cb.update(&self.context, bytes_of(preview))?;
            self.preview.set(Some(*preview));
        }
        Ok(())
    }

    /// The current b9 with `renderTargetSize/InvSize` of a `width`×`height` target, in `target_scene_cb`.
    pub fn scene_for_target(&self, width: u32, height: u32) -> Result<&GpuBuffer> {
        let mut s = self.scene.get();
        s.render_target_width = width;
        s.render_target_height = height;
        s.render_target_inv_size = [1.0 / width as f32, 1.0 / height as f32];
        self.target_scene_cb.update(&self.context, bytes_of(&s))?;
        Ok(&self.target_scene_cb)
    }

    /// Writes instance elements 1..n (element 0 is never referenced: a pass's first draw uses StartInstanceLocation 1);
    /// element 0 and the rest are zeros.
    pub fn upload_instances(&self, objects: &[ObjectConsts]) -> Result<()> {
        if objects.len() + 1 > MAX_INSTANCES {
            bail!("at most {} draws per pass", MAX_INSTANCES - 1);
        }
        self.instance_data.update_zero_padded(&self.context, bytes_of_slice(objects), size_of::<ObjectConsts>())
    }

    /// The b11 buffer holding `bones` (identified by its address), uploaded on first use. Within a frame an upload
    /// serves every pass (a frame's poses don't change while it's drawn).
    pub fn bones_for(&self, bones: &Rc<[u8]>) -> Result<ID3D11Buffer> {
        let key = bones.as_ptr() as usize;
        if let Some(&i) = self.bones_uploaded.borrow().get(&key) {
            return Ok(self.bone_pool.borrow()[i].buffer.clone());
        }
        let index = self.bones_uploaded.borrow().len();
        if index == self.bone_pool.borrow().len() {
            let b = GpuBuffer::constant(&self.device, BONES_SIZE, "cb11 bones")?;
            self.bone_pool.borrow_mut().push(b);
        }
        let pool = self.bone_pool.borrow();
        let cb = &pool[index];
        cb.update(&self.context, &bones[..bones.len().min(BONES_SIZE)])?;
        self.bones_uploaded.borrow_mut().insert(key, index);
        Ok(cb.buffer.clone())
    }

    pub fn begin_frame(&self) {
        self.bones_uploaded.borrow_mut().clear();
        self.in_frame.set(true);
    }

    pub fn end_frame(&self) {
        self.bones_uploaded.borrow_mut().clear();
        self.in_frame.set(false);
    }

    /// The start of a scene pass: outside a frame, bone uploads serve only this pass.
    pub fn begin_scene_pass(&self) {
        if !self.in_frame.get() {
            self.bones_uploaded.borrow_mut().clear();
        }
    }
}
