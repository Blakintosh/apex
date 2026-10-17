//! Material techniques as the frame draws them (C# `MaterialPassFactory`): the data layer binds a technique's stages
//! (cached DXBC, `$Globals` bytes) and the images load on the CPU ([`prepare_pass`], any thread); on the device the
//! programs, `$Globals` buffers, images (shared per device by cache file), samplers and the techsetdef `State` are made
//! ([`MaterialFactory::create`], the render thread).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, bail};
use ap_render_data::assets::CachedImage;
use ap_render_data::shaders::{ShaderStage, reads_constant};
use ap_render_data::techsets::{EvaluatedMaterial, EvaluatedTexture, SamplerDescription, StageBinding, StateDescription, TechniqueDefinition, bind_technique};
use rayon::prelude::*;
use windows::Win32::Graphics::Direct3D11::*;

use crate::constants::{SCENE_TIME_OFFSET, names};
use crate::data::RenderData;
use crate::gpu::{GpuBuffer, GpuTexture};
use crate::passes::lighting::upload_image;
use crate::passes::{MaterialPass, MaterialState};
use crate::shaders::{ProgramCache, ShaderBindings, Stage};

/// An image of a prepared pass: the binding it goes to and the loaded image (`None` when unresolved, or after its data
/// was released once it reached the GPU; then a later create reads it again).
pub struct PreparedImage {
    pub binding_name: String,
    pub texture: EvaluatedTexture,
    image: Mutex<Option<Arc<CachedImage>>>,
    released: std::sync::atomic::AtomicBool,
}

impl PreparedImage {
    pub fn image(&self) -> Option<Arc<CachedImage>> {
        self.image.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn is_released(&self) -> bool {
        self.released.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Drops the image data (it's on the GPU); the flag is set before the image goes.
    pub fn release(&self) {
        let mut g = self.image.lock().unwrap_or_else(PoisonError::into_inner);
        if g.is_some() {
            self.released.store(true, std::sync::atomic::Ordering::Release);
            *g = None;
        }
    }
}

/// A technique bound and loaded on the CPU, ready to make on a device.
pub struct PreparedPass {
    pub technique: TechniqueDefinition,
    pub stages: Vec<StageBinding>,
    pub images: Vec<PreparedImage>,
    pub warnings: Vec<String>,
    /// Images APE couldn't load either: APE then fails the material.
    pub missing_images: Vec<String>,
    /// A stage reads cb9 `time`.
    pub reads_scene_time: bool,
}

/// Binds `technique`'s stages to `material` and loads every image (in parallel; warnings keep stage/texture order).
pub fn prepare_pass(data: &RenderData, material: &EvaluatedMaterial, technique: &TechniqueDefinition) -> Result<PreparedPass> {
    let stages = bind_technique(&data.shaders, technique, material).map_err(|e| anyhow::anyhow!("{}: {e}", technique.name))?;
    let textures: Vec<(String, EvaluatedTexture)> = stages.iter().flat_map(|s| s.textures.iter().map(|t| (t.binding.name.clone(), t.texture.clone()))).collect();
    let resolved: Vec<_> = textures.par_iter().map(|(_, t)| data.resolve_image(t)).collect();
    let mut warnings = Vec::new();
    for st in &stages {
        for e in &st.errors {
            warnings.push(format!("{} {}: {e}", technique.name, st.stage.key));
        }
    }
    let mut images = Vec::new();
    let mut missing = Vec::new();
    for ((binding, texture), r) in textures.into_iter().zip(resolved) {
        // An empty slot (an unused tintMask) stays unbound, as in APE; only real misses are reported.
        if r.image.is_none() && !texture.image_name.is_empty() {
            let error = r.error.unwrap_or_default();
            // A converter that can't run is one problem for the install: its message names no image, so the model's
            // repeats of it are dropped (`prepare_model`).
            warnings.push(if r.converter_blocked { error } else { format!("{} = {}: {error}", texture.name, texture.image_name) });
        }
        if r.missing {
            missing.push(texture.image_name.clone());
        }
        images.push(PreparedImage { binding_name: binding, texture, image: Mutex::new(r.image), released: Default::default() });
    }
    let reads_scene_time = stages.iter().any(reads_scene_time);
    Ok(PreparedPass { technique: technique.clone(), stages, images, warnings, missing_images: missing, reads_scene_time })
}

/// Whether a stage's program reads cb9 `time` (scrolling, flowing, pulsing materials).
fn reads_scene_time(stage: &StageBinding) -> bool {
    stage.reflection.find_binding(names::SCENE).is_some_and(|cb| {
        reads_constant(&stage.binary.dxbc, cb.bind_point as u32, (SCENE_TIME_OFFSET / 16) as u32, (SCENE_TIME_OFFSET % 16 / 4) as u32)
    })
}

/// The loaded images of one device, shared by every material on it (a texture goes with the last pass using it).
#[derive(Default)]
pub struct DeviceImages {
    images: RefCell<HashMap<String, Weak<GpuTexture>>>,
}

impl DeviceImages {
    fn get(&self, device: &ID3D11Device, image: &CachedImage, name: &str) -> Result<Rc<GpuTexture>> {
        let key = image.cache_paths.iter().map(|p| p.to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("|");
        if let Some(t) = self.images.borrow().get(&key).and_then(Weak::upgrade) {
            return Ok(t);
        }
        let t = Rc::new(upload_image(device, image, name)?);
        let mut map = self.images.borrow_mut();
        map.retain(|_, w| w.strong_count() > 0);
        map.insert(key, Rc::downgrade(&t));
        Ok(t)
    }

    /// Images on the GPU now.
    pub fn len(&self) -> usize {
        self.images.borrow().values().filter(|w| w.strong_count() > 0).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Makes material passes on one device.
pub struct MaterialFactory<'a> {
    /// Free-threaded: a worker may make materials with its own cache (nothing here touches the immediate context).
    pub device: &'a ID3D11Device,
    pub programs: &'a ProgramCache,
    pub images: &'a DeviceImages,
    pub data: &'a RenderData,
}

impl MaterialFactory<'_> {
    /// GPU objects for a prepared pass.
    pub fn create(&self, prepared: &PreparedPass) -> Result<MaterialPass> {
        let technique = &prepared.technique;
        let (mut vs, mut ps) = (None, None);
        let mut globals: Vec<(Stage, GpuBuffer)> = Vec::new();
        let mut samplers: Vec<(String, ID3D11SamplerState)> = Vec::new();
        for st in &prepared.stages {
            let key = format!("{}/{}/{}", st.binary.key.cache_folder(), st.binary.key.entry_point(), st.binary.code_key);
            let program = self.programs.add(self.device, &key, &st.binary.dxbc)?;
            match st.stage.stage {
                ShaderStage::Vertex => vs = Some(program.clone()),
                ShaderStage::Pixel => ps = Some(program.clone()),
                other => bail!("{}: a {other:?} stage isn't drawn by the preview", technique.name),
            }
            if let Some(bytes) = &st.material_constants {
                globals.push((program.stage, GpuBuffer::immutable_constant(self.device, bytes, &format!("{} {:?} $Globals", technique.name, program.stage))?));
            }
            for s in &st.samplers {
                samplers.push((s.binding.name.clone(), self.sampler(&s.sampler.description)?));
            }
        }
        let vs = vs.with_context(|| format!("technique '{}' has no vertex shader", technique.name))?;
        let programs: Vec<_> = std::iter::once(vs.clone()).chain(ps.clone()).collect();
        let bindings = ShaderBindings::new(&programs)?;
        for (stage, cb) in &globals {
            bindings.try_set_stage_constant_buffer(*stage, "$Globals", Some(&cb.buffer));
        }
        // Released image data is read from the image cache again, in parallel.
        let reloaded: Vec<Option<Arc<CachedImage>>> = prepared
            .images
            .par_iter()
            .map(|img| img.image().or_else(|| if img.is_released() { self.data.resolve_image(&img.texture).image } else { None }))
            .collect();
        let mut textures = Vec::new();
        for (img, loaded) in prepared.images.iter().zip(reloaded) {
            if let Some(image) = loaded {
                let t = self.images.get(self.device, &image, &img.texture.image_name)?;
                bindings.try_set_resource(&img.binding_name, t.srv.as_ref())?;
                textures.push(t);
            }
        }
        for (name, s) in &samplers {
            bindings.try_set_sampler(name, Some(s))?;
        }
        let state = technique.state.as_deref().map(|s| self.state(s)).transpose()?;
        Ok(MaterialPass { vertex_shader: vs, pixel_shader: ps, bindings, state, textures, reads_scene_time: prepared.reads_scene_time })
    }

    fn sampler(&self, d: &SamplerDescription) -> Result<ID3D11SamplerState> {
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER(d.filter as i32),
            AddressU: D3D11_TEXTURE_ADDRESS_MODE(d.address_u as i32),
            AddressV: D3D11_TEXTURE_ADDRESS_MODE(d.address_v as i32),
            AddressW: D3D11_TEXTURE_ADDRESS_MODE(d.address_w as i32),
            MipLODBias: d.mip_lod_bias,
            MaxAnisotropy: d.max_anisotropy,
            ComparisonFunc: D3D11_COMPARISON_FUNC(d.comparison as i32),
            BorderColor: d.border_color,
            MinLOD: d.min_lod,
            MaxLOD: d.max_lod,
        };
        let mut s = None;
        // SAFETY: a valid descriptor (the data layer's enums carry D3D11's values).
        unsafe { self.device.CreateSamplerState(&desc, Some(&mut s)) }?;
        s.context("no sampler")
    }

    /// A compiled techsetdef `State` as D3D11 objects (objects win over the stage's state words).
    fn state(&self, d: &StateDescription) -> Result<MaterialState> {
        let mut blend = D3D11_BLEND_DESC { AlphaToCoverageEnable: d.blend.alpha_to_coverage.into(), IndependentBlendEnable: d.blend.independent_blend.into(), ..Default::default() };
        for (dst, rt) in blend.RenderTarget.iter_mut().zip(d.blend.render_targets.iter()) {
            *dst = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: rt.blend_enable.into(),
                SrcBlend: D3D11_BLEND(rt.src_blend as i32),
                DestBlend: D3D11_BLEND(rt.dest_blend as i32),
                BlendOp: D3D11_BLEND_OP(rt.blend_op as i32),
                SrcBlendAlpha: D3D11_BLEND(rt.src_blend_alpha as i32),
                DestBlendAlpha: D3D11_BLEND(rt.dest_blend_alpha as i32),
                BlendOpAlpha: D3D11_BLEND_OP(rt.blend_op_alpha as i32),
                RenderTargetWriteMask: rt.write_mask,
            };
        }
        let face = |f: &ap_render_data::techsets::StencilFaceDescription| D3D11_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D11_STENCIL_OP(f.fail_op as i32),
            StencilDepthFailOp: D3D11_STENCIL_OP(f.depth_fail_op as i32),
            StencilPassOp: D3D11_STENCIL_OP(f.pass_op as i32),
            StencilFunc: D3D11_COMPARISON_FUNC(f.function as i32),
        };
        let ds = &d.depth_stencil;
        let depth = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: ds.depth_enable.into(),
            DepthWriteMask: if ds.depth_write { D3D11_DEPTH_WRITE_MASK_ALL } else { D3D11_DEPTH_WRITE_MASK_ZERO },
            DepthFunc: D3D11_COMPARISON_FUNC(ds.depth_function as i32),
            StencilEnable: ds.stencil_enable.into(),
            StencilReadMask: ds.stencil_read_mask,
            StencilWriteMask: ds.stencil_write_mask,
            FrontFace: face(&ds.front_face),
            BackFace: face(&ds.back_face),
        };
        let r = &d.rasterizer;
        let raster = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_MODE(r.fill_mode as i32),
            CullMode: D3D11_CULL_MODE(r.cull_mode as i32),
            FrontCounterClockwise: r.front_counter_clockwise.into(),
            DepthBias: r.depth_bias,
            DepthBiasClamp: r.depth_bias_clamp,
            SlopeScaledDepthBias: r.slope_scaled_depth_bias,
            DepthClipEnable: r.depth_clip_enable.into(),
            ScissorEnable: r.scissor_enable.into(),
            MultisampleEnable: r.multisample_enable.into(),
            AntialiasedLineEnable: r.antialiased_line_enable.into(),
        };
        let device = self.device;
        let (mut b, mut z, mut ra) = (None, None, None);
        // SAFETY: valid descriptors (the data layer's enums carry D3D11's values).
        unsafe {
            device.CreateBlendState(&blend, Some(&mut b))?;
            device.CreateDepthStencilState(&depth, Some(&mut z))?;
            device.CreateRasterizerState(&raster, Some(&mut ra))?;
        }
        Ok(MaterialState {
            blend: b.context("blend")?,
            depth_stencil: z.context("depth")?,
            rasterizer: ra.context("raster")?,
            stencil_ref: (d.stencil_ref & 0xFF) as u32,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ap_render_data::assets::{CachedImage, ImageLevel};
    use viewport::{Gpu, GpuOptions};

    use super::*;

    fn image(path: &str) -> CachedImage {
        CachedImage {
            dxgi_format: 28,
            alpha_type: 0,
            faces: vec![vec![ImageLevel { width: 4, height: 4, bits_per_pixel: 32, data: vec![200; 64] }]],
            is_cube: false,
            cache_paths: vec![PathBuf::from(path)],
        }
    }

    #[test]
    fn ap_rnd_23_images_are_shared_by_cache_file_and_go_with_the_last_user() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let images = DeviceImages::default();
        let a = images.get(gpu.device(), &image("C:/cache/a.lz4"), "a").expect("a");
        // The same cache file (any case) is the same texture, however many materials ask.
        let again = images.get(gpu.device(), &image("c:/CACHE/a.lz4"), "other name").expect("again");
        assert!(Rc::ptr_eq(&a, &again));
        let b = images.get(gpu.device(), &image("C:/cache/b.lz4"), "b").expect("b");
        assert!(!Rc::ptr_eq(&a, &b));
        assert_eq!(images.len(), 2);
        // A texture goes with its last user; the other stays.
        drop(a);
        assert_eq!(images.len(), 2, "one user is left");
        drop(again);
        assert_eq!(images.len(), 1);
        drop(b);
        assert!(images.is_empty());
        // Asking again after the release uploads afresh.
        let c = images.get(gpu.device(), &image("C:/cache/a.lz4"), "a").expect("c");
        assert_eq!(images.len(), 1);
        drop(c);
    }
}
