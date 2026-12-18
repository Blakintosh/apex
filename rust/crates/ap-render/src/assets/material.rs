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
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D11::*;

use crate::constants::{SCENE_TIME_OFFSET, names};
use crate::data::RenderData;
use crate::gpu::{GpuBuffer, GpuTexture};
use crate::passes::lighting::upload_image;
use crate::passes::{MaterialPass, MaterialState, Primitive};
use crate::shaders::{ProgramCache, ShaderBindings, Stage, hull_input_control_points};

/// How a technique's draws are assembled, from its stages and their DXBC: triangle lists, or patches of the hull
/// shader's input control point count when it tessellates. `Err` says why the preview can't draw it as it is. Preview
/// meshes are triangle lists, so a patch takes three indices (one, each vertex its own patch, is fine too); other patch
/// sizes would stitch unrelated vertices together.
pub fn plan_primitive(stages: &[(ShaderStage, &[u8])]) -> Result<Primitive, String> {
    let find = |s: ShaderStage| stages.iter().find(|(stage, _)| *stage == s).map(|(_, dxbc)| *dxbc);
    if let Some((other, _)) = stages.iter().find(|(s, _)| matches!(s, ShaderStage::Geometry | ShaderStage::Compute)) {
        return Err(format!("a {other:?} stage isn't drawn by the preview"));
    }
    match (find(ShaderStage::Hull), find(ShaderStage::Domain)) {
        (None, None) => Ok(Primitive::Triangles),
        (Some(_), None) => Err("a hull shader without a domain shader".to_owned()),
        (None, Some(_)) => Err("a domain shader without a hull shader".to_owned()),
        (Some(hs), Some(_)) => match hull_input_control_points(hs) {
            Some(n @ (1 | 3)) => Ok(Primitive::Patches(n)),
            Some(n) => Err(format!("the hull shader takes {n}-point patches, and preview meshes are triangles")),
            None => Err("the hull shader declares no input control point count".to_owned()),
        },
    }
}

/// What draws a tessellated technique where tessellation can't: the same technique slot of an untessellated techset.
#[derive(Clone, Debug)]
pub struct StandIn {
    /// What it is, for the warning ("lit_advanced_fullspec_parallax", "$default").
    pub label: String,
    pub material: EvaluatedMaterial,
    pub technique: TechniqueDefinition,
}

impl StandIn {
    /// Whether it draws without tessellation (or any stage the preview doesn't draw).
    pub fn is_plain(&self) -> bool {
        self.technique.stages.iter().all(|s| matches!(s.stage, ShaderStage::Vertex | ShaderStage::Pixel))
    }
}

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

    /// Another binding of the same image (data shared; released on its own).
    pub fn duplicate(&self) -> PreparedImage {
        PreparedImage { binding_name: self.binding_name.clone(), texture: self.texture.clone(), image: Mutex::new(self.image()), released: self.is_released().into() }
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
    /// A stage reads `ApexPreviewConstBuffer` (the preview's ADS state).
    pub reads_aim: bool,
    /// How its draws are assembled, or why the preview can't draw it as it is (its images aren't loaded then).
    pub primitive: Result<Primitive, String>,
    /// What draws it instead when its tessellation can't be made on the device.
    pub stand_in: Option<Arc<StandIn>>,
}

impl PreparedPass {
    pub fn tessellates(&self) -> bool {
        matches!(self.primitive, Ok(Primitive::Patches(_)))
    }
}

/// Binds `technique`'s stages to `material` and loads every image (in parallel; warnings keep stage/texture order).
pub fn prepare_pass(data: &RenderData, material: &EvaluatedMaterial, technique: &TechniqueDefinition) -> Result<PreparedPass> {
    let stages = bind_technique(&data.shaders, technique, material).map_err(|e| anyhow::anyhow!("{}: {e}", technique.name))?;
    let primitive = plan_primitive(&stages.iter().map(|s| (s.stage.stage, s.binary.dxbc.as_slice())).collect::<Vec<_>>());
    // A technique that can't be drawn as it is gets replaced: its images aren't loaded.
    let textures: Vec<(String, EvaluatedTexture)> = stages.iter().filter(|_| primitive.is_ok()).flat_map(|s| s.textures.iter().map(|t| (t.binding.name.clone(), t.texture.clone()))).collect();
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
    let reads_aim = stages.iter().any(|s| s.reflection.find_binding(names::PREVIEW).is_some());
    Ok(PreparedPass { technique: technique.clone(), stages, images, warnings, missing_images: missing, reads_scene_time, reads_aim, primitive, stand_in: None })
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
    /// GPU objects for a prepared pass. A tessellated pass the device can't make is drawn by its stand-in, and says so
    /// in [`MaterialPass::note`].
    pub fn create(&self, prepared: &PreparedPass) -> Result<MaterialPass> {
        match (self.create_exact(prepared), &prepared.stand_in) {
            (Ok(pass), _) => Ok(pass),
            (Err(e), Some(stand_in)) if prepared.tessellates() => {
                let name = &prepared.technique.name;
                let replacement = prepare_pass(self.data, &stand_in.material, &stand_in.technique)?;
                let mut pass = self.create_exact(&replacement).with_context(|| format!("{name} without tessellation ({e:#})"))?;
                pass.note = Some(format!("{name}: drawn without tessellation, as {}'s: {e:#}", stand_in.label));
                Ok(pass)
            }
            (Err(e), _) => Err(e),
        }
    }

    fn create_exact(&self, prepared: &PreparedPass) -> Result<MaterialPass> {
        let technique = &prepared.technique;
        let primitive = prepared.primitive.clone().map_err(|e| anyhow::anyhow!("{}: {e}", technique.name))?;
        // SAFETY: a plain query of a live device.
        if matches!(primitive, Primitive::Patches(_)) && unsafe { self.device.GetFeatureLevel() }.0 < D3D_FEATURE_LEVEL_11_0.0 {
            bail!("{}: the device has no tessellation (below feature level 11_0)", technique.name);
        }
        let (mut vs, mut ps, mut hs, mut ds) = (None, None, None, None);
        let mut globals: Vec<(Stage, GpuBuffer)> = Vec::new();
        let mut samplers: Vec<(String, ID3D11SamplerState)> = Vec::new();
        for st in &prepared.stages {
            let key = format!("{}/{}/{}", st.binary.key.cache_folder(), st.binary.key.entry_point(), st.binary.code_key);
            let program = self.programs.add(self.device, &key, &st.binary.dxbc)?;
            match st.stage.stage {
                ShaderStage::Vertex => vs = Some(program.clone()),
                ShaderStage::Hull => hs = Some(program.clone()),
                ShaderStage::Domain => ds = Some(program.clone()),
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
        let programs: Vec<_> = std::iter::once(vs.clone()).chain(hs).chain(ds).chain(ps.clone()).collect();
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
        Ok(MaterialPass { vertex_shader: vs, pixel_shader: ps, bindings, state, textures, reads_scene_time: prepared.reads_scene_time, primitive, note: None })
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
    use crate::shaders::compile_inline;
    use crate::shaders::program_tests::{container, input_control_points};
    use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_3_CONTROL_POINT_PATCHLIST, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};

    #[test]
    fn ap_rnd_tess_a_technique_draws_triangles_or_its_hull_shaders_patches() {
        let (vs, ps) = (container(&[]), container(&[]));
        let hs = |n| container(&[0x71 | (1 << 24), input_control_points(n)]);
        let plain = plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Pixel, &ps)]);
        assert_eq!(plain, Ok(Primitive::Triangles));
        assert_eq!(plain.unwrap().topology(), D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let (h3, ds) = (hs(3), container(&[]));
        let tess = plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Hull, &h3), (ShaderStage::Domain, &ds), (ShaderStage::Pixel, &ps)]);
        assert_eq!(tess, Ok(Primitive::Patches(3)));
        assert_eq!(tess.unwrap().topology(), D3D11_PRIMITIVE_TOPOLOGY_3_CONTROL_POINT_PATCHLIST);
        // Each vertex its own patch is drawable from a triangle list; a 4- or 16-point patch isn't.
        assert_eq!(plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Hull, &hs(1)), (ShaderStage::Domain, &ds)]), Ok(Primitive::Patches(1)));
        let quads = plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Hull, &hs(4)), (ShaderStage::Domain, &ds)]);
        assert!(quads.unwrap_err().contains("4-point patches"));
        // Half a tessellator, a hull shader with no patch size, or a geometry shader can't be drawn as they are.
        assert!(plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Hull, &h3)]).is_err());
        assert!(plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Domain, &ds)]).is_err());
        assert!(plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Hull, &vs), (ShaderStage::Domain, &ds)]).is_err());
        assert!(plan_primitive(&[(ShaderStage::Vertex, &vs), (ShaderStage::Geometry, &vs), (ShaderStage::Pixel, &ps)]).is_err());
    }

    /// The shape of the game's tessellation stages: the VS reads the camera and its `$Globals`, the HS only its patch,
    /// the DS its own `$Globals`, the camera and a sampled height map.
    const TESS_SOURCE: &str = r#"
cbuffer CodeSceneConstBuffer : register(b1) { float4 eye; };
float tessSpacing;
float tessDisplace;
Texture2D heightMap : register(t0);
SamplerState heightSampler : register(s0);
struct CP { float3 p : POSITION; };
struct PC { float e[3] : SV_TessFactor; float i : SV_InsideTessFactor; };
CP vs(float3 p : POSITION) { CP o; o.p = p * tessSpacing + eye.xyz; return o; }
PC pc(InputPatch<CP, 3> ip) { PC c; c.e[0] = c.e[1] = c.e[2] = 4; c.i = 4; return c; }
[domain("tri")] [partitioning("integer")] [outputtopology("triangle_cw")] [outputcontrolpoints(3)] [patchconstantfunc("pc")]
CP hs(InputPatch<CP, 3> ip, uint id : SV_OutputControlPointID) { return ip[id]; }
[domain("tri")]
float4 ds(PC c, float3 b : SV_DomainLocation, const OutputPatch<CP, 3> op) : SV_Position {
    float3 p = op[0].p * b.x + op[1].p * b.y + op[2].p * b.z;
    p.z += heightMap.SampleLevel(heightSampler, p.xy, 0).r * tessDisplace + eye.w;
    return float4(p, 1);
}
float4 ps() : SV_Target { return heightMap.Sample(heightSampler, float2(0, 0)); }
"#;

    #[test]
    fn ap_rnd_tess_every_stage_of_a_tessellated_pipeline_takes_its_bindings_by_name() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let device = gpu.device();
        let programs = ProgramCache::default();
        let code: Vec<(Stage, Vec<u8>)> = [(Stage::Vertex, "vs", "vs_5_0"), (Stage::Hull, "hs", "hs_5_0"), (Stage::Domain, "ds", "ds_5_0"), (Stage::Pixel, "ps", "ps_5_0")]
            .into_iter()
            .map(|(stage, entry, profile)| (stage, compile_inline(TESS_SOURCE, entry, profile).expect(entry)))
            .collect();
        let made: Vec<_> = code.iter().map(|(stage, dxbc)| programs.add(device, &format!("{stage:?}"), dxbc).expect("program")).collect();
        assert_eq!(made.iter().map(|p| p.stage).collect::<Vec<_>>(), [Stage::Vertex, Stage::Hull, Stage::Domain, Stage::Pixel]);
        // The compiler's declaration agrees with the patch the HLSL takes.
        let stages = [ShaderStage::Vertex, ShaderStage::Hull, ShaderStage::Domain, ShaderStage::Pixel];
        let plan: Vec<(ShaderStage, &[u8])> = stages.iter().zip(&code).map(|(s, (_, dxbc))| (*s, dxbc.as_slice())).collect();
        assert_eq!(plan_primitive(&plan), Ok(Primitive::Patches(3)));

        let bindings = ShaderBindings::new(&made).expect("one pipeline");
        assert!(bindings.get(Stage::Hull).is_some() && bindings.get(Stage::Domain).is_some());
        let globals = GpuBuffer::immutable_constant(device, &[0; 16], "$Globals").expect("cb");
        // `$Globals` is per stage: the VS's and DS's differ, and the HS and PS read none.
        assert!(bindings.try_set_stage_constant_buffer(Stage::Vertex, "$Globals", Some(&globals.buffer)));
        assert!(bindings.try_set_stage_constant_buffer(Stage::Domain, "$Globals", Some(&globals.buffer)));
        assert!(!bindings.try_set_stage_constant_buffer(Stage::Hull, "$Globals", Some(&globals.buffer)));
        assert!(!bindings.try_set_stage_constant_buffer(Stage::Pixel, "$Globals", Some(&globals.buffer)));
        // Code buffers, the domain shader's height map and its sampler go by name to every stage that reads them.
        let scene = GpuBuffer::immutable_constant(device, &[0; 16], "cb1").expect("cb");
        assert!(bindings.try_set_constant_buffer(names::SCENE, Some(&scene.buffer)).expect("a cbuffer"));
        let height = Rc::new(upload_image(device, &image("C:/cache/h.lz4"), "height").expect("texture"));
        assert!(bindings.try_set_resource("heightMap", height.srv.as_ref()).expect("an SRV"));
        assert_eq!(bindings.unassigned(), ["heightSampler"]);
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_WRAP,
            AddressV: D3D11_TEXTURE_ADDRESS_WRAP,
            AddressW: D3D11_TEXTURE_ADDRESS_WRAP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        // SAFETY: a valid descriptor.
        unsafe { device.CreateSamplerState(&desc, Some(&mut sampler)) }.expect("sampler");
        assert!(bindings.try_set_sampler("heightSampler", sampler.as_ref()).expect("a sampler"));
        assert!(bindings.unassigned().is_empty());
        // Applying sets all four stages; a plain pipeline after it clears the hull and domain stages.
        let ctx = gpu.context();
        bindings.apply(ctx, None);
        let (mut h, mut d) = (None, None);
        // SAFETY: reading back the bound stages.
        unsafe { ctx.HSGetShader(&mut h, None, None) };
        // SAFETY: as above.
        unsafe { ctx.DSGetShader(&mut d, None, None) };
        assert!(h.is_some() && d.is_some());
        let plain = ShaderBindings::new(&[made[0].clone(), made[3].clone()]).expect("VS + PS");
        plain.apply(ctx, Some(&bindings));
        let (mut h, mut d) = (None, None);
        // SAFETY: as above.
        unsafe { ctx.HSGetShader(&mut h, None, None) };
        // SAFETY: as above.
        unsafe { ctx.DSGetShader(&mut d, None, None) };
        assert!(h.is_none() && d.is_none(), "the tessellation stages don't leak into the next pipeline");
    }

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
