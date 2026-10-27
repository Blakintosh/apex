//! The frame's compute passes (C# `ComputePasses`, `HemiAoConstants`): HemiAO (MiniEngine SSAO), light culling,
//! deferred lighting and OIT.

use std::cell::RefCell;

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11ShaderResourceView, ID3D11UnorderedAccessView};

use super::context::RenderContext;
use super::lighting::{SceneLighting, bind_lighting};
use super::quad::{dispatch, groups_for};
use crate::constants::{ObjectConsts, SsaoConsts, names};
use crate::gpu::{GpuBuffer, GpuTexture, bytes_of};
use crate::shaders::{CodeShader, ShaderBindings};
use crate::states::{FILTER_NOMIP_NEAREST, TILE_BOTH};
use crate::targets::{TargetSet, id, info};

/// SampleThickness² as the exe stores it (.rdata 0x1408FAF3C..68).
const THICKNESS_SQUARED: [u32; 12] =
    [0x3f75c28f, 0x3f570a3d, 0x3f23d70a, 0x3eb851ea, 0x3f6b851e, 0x3f4ccccc, 0x3f199999, 0x3ea3d708, 0x3f2e147a, 0x3ef5c28e, 0x3e4cccc8, 0x3e8f5c28];

/// b12 of a HemiAO render dispatch over a `width`×`height` source (a slice for the interleaved atlases), as
/// `Gfx_RenderSSAO_HemiAO` (0x1404a3250) builds it. `tan_half_fov` scales the thickness multiplier (MiniEngine's
/// `TanHalfFovH`): Apex's preview fixes it at 1, a host with a real camera passes tan(half the vertical fov).
pub fn hemi_ao_render(width: u32, height: u32, tan_half_fov: f32) -> SsaoConsts {
    let mut c = SsaoConsts::default();
    let th: [f32; 12] = THICKNESS_SQUARED.map(|b| f32::from_bits(b).sqrt());
    // MiniEngine doubles the thickness multiplier for array size 1; a Texture2D reports 0, so it never does.
    let thickness_multiplier = tan_half_fov * 2.0 * 10.0 / width as f32;
    let inverse_range = 1.0 / thickness_multiplier;
    for (dst, t) in c.inv_thickness_table.iter_mut().zip(th) {
        *dst = inverse_range / t;
    }
    let w = [0.0, th[1] * 4.0, 0.0, th[3] * 4.0, th[4] * 4.0, 0.0, th[6] * 8.0, 0.0, th[8] * 4.0, 0.0, 0.0, th[11] * 4.0];
    let mut sum = 0.0f32;
    for x in w {
        sum += x;
    }
    for (dst, x) in c.sample_weight_table.iter_mut().zip(w) {
        *dst = x / sum;
    }
    c.inv_slice_dimension = [1.0 / width as f32, 1.0 / height as f32];
    c.reject_fadeoff = 0.4;
    c.insensitivity = 1.25;
    c
}

/// b12 of the blur-and-upsample dispatch: `low` = DS4x, `high` = DS2x, `destination_width` = AoResult's.
pub fn hemi_ao_blur_upsample(low: (u32, u32), high: (u32, u32), destination_width: u32) -> SsaoConsts {
    let dest = destination_width as f32;
    let mut blur = 1.0 - 10f32.powf(-3.0) * dest / low.0 as f32;
    blur *= blur;
    let upsample = 10f32.powf(-5.0);
    SsaoConsts {
        inv_low_resolution: [1.0 / low.0 as f32, 1.0 / low.1 as f32],
        inv_high_resolution: [1.0 / high.0 as f32, 1.0 / high.1 as f32],
        noise_filter_strength: 1.0 / (10f32.powf(-3.0) + upsample),
        step_size: dest / low.0 as f32,
        blur_tolerance: blur,
        upsample_tolerance: upsample,
        ..SsaoConsts::default()
    }
}

/// The four b12 blocks of the chain (dispatches 2–5) for a window size.
pub fn hemi_ao_for_window(width: u32, height: u32, tan_half_fov: f32) -> [SsaoConsts; 4] {
    let size = |i: usize| info(i).size_for(width, height);
    let (ds4a, ds4, ds2a, ds2, result) = (size(id::HEMI_AO_DEPTH_4X_ATLAS), size(id::HEMI_AO_DEPTH_4X), size(id::HEMI_AO_DEPTH_2X_ATLAS), size(id::HEMI_AO_DEPTH_2X), size(id::SSAO));
    [hemi_ao_render(ds4a.0, ds4a.1, tan_half_fov), hemi_ao_render(ds4.0, ds4.1, tan_half_fov), hemi_ao_render(ds2a.0, ds2a.1, tan_half_fov), hemi_ao_blur_upsample(ds4, ds2, result.0)]
}

/// Gfx::RenderSSAO_HemiAO: prepare depth (DS2x, DS2xAtlas, DS4x, DS4xAtlas), render on DS4xAtlas, DS4x and
/// DS2xAtlas, then blur-and-upsample into RT7. Each of dispatches 2–5 has its own b12, re-uploaded only when it changes.
pub struct HemiAoPass {
    prepare: ShaderBindings,
    render_interleaved: ShaderBindings,
    render: ShaderBindings,
    blur: ShaderBindings,
    cbs: [GpuBuffer; 4],
    uploaded: RefCell<[Option<SsaoConsts>; 4]>,
    tan_half_fov: std::cell::Cell<f32>,
}

impl HemiAoPass {
    pub fn new(rc: &RenderContext) -> Result<HemiAoPass> {
        let one = |s: CodeShader| -> Result<ShaderBindings> { ShaderBindings::new(&[rc.code_shader(s)?]) };
        Ok(HemiAoPass {
            prepare: one(CodeShader::HemiAoPrepareDepth)?,
            render_interleaved: one(CodeShader::HemiAoRenderInterleaved)?,
            render: one(CodeShader::HemiAoRender)?,
            blur: one(CodeShader::HemiAoBlurUpsample)?,
            cbs: [
                GpuBuffer::constant(&rc.device, size_of::<SsaoConsts>(), "cb12 ssao dispatch 2")?,
                GpuBuffer::constant(&rc.device, size_of::<SsaoConsts>(), "cb12 ssao dispatch 3")?,
                GpuBuffer::constant(&rc.device, size_of::<SsaoConsts>(), "cb12 ssao dispatch 4")?,
                GpuBuffer::constant(&rc.device, size_of::<SsaoConsts>(), "cb12 ssao dispatch 5")?,
            ],
            uploaded: RefCell::new([None; 4]),
            tan_half_fov: std::cell::Cell::new(1.0),
        })
    }

    /// tan(half the vertical fov) of the camera the next runs see; 1 (the default) is Apex's preview behaviour.
    pub fn set_tan_half_fov(&self, tan_half_fov: f32) {
        self.tan_half_fov.set(tan_half_fov);
    }

    fn constants(&self, rc: &RenderContext, index: usize, c: &SsaoConsts) -> Result<&GpuBuffer> {
        let mut up = self.uploaded.borrow_mut();
        if up[index].as_ref() != Some(c) {
            self.cbs[index].update(&rc.context, bytes_of(c))?;
            up[index] = Some(*c);
        }
        Ok(&self.cbs[index])
    }

    /// Runs the chain on DS0 (`depth`, R32_FLOAT_X8X24) and returns RT7.
    pub fn run<'t>(&self, rc: &RenderContext, t: &'t TargetSet, depth: &ID3D11ShaderResourceView) -> Result<&'t GpuTexture> {
        let consts = hemi_ao_for_window(t.width, t.height, self.tan_half_fov.get());
        // s2 "LinearSampler" is whatever APE left bound: sampler object 166 = POINT, WRAP, MaxLOD 0 (all captures).
        let linear = rc.states.sampler(FILTER_NOMIP_NEAREST | TILE_BOTH)?;
        let (ds2, ds4, ds2a, ds4a) = (t.get(id::HEMI_AO_DEPTH_2X)?, t.get(id::HEMI_AO_DEPTH_4X)?, t.get(id::HEMI_AO_DEPTH_2X_ATLAS)?, t.get(id::HEMI_AO_DEPTH_4X_ATLAS)?);
        let (ao2i, ao4i, ao4) = (t.get(id::HEMI_AO_OCCLUSION_2X_INTERLEAVED)?, t.get(id::HEMI_AO_OCCLUSION_4X_INTERLEAVED)?, t.get(id::HEMI_AO_OCCLUSION_4X)?);
        let result = t.get(id::SSAO)?;
        let ctx = &rc.context;

        let p = &self.prepare;
        p.set_resource("GBufferDepth", depth)?;
        p.set_uav("DS2x", ds2.uav()?)?;
        p.set_uav("DS2xAtlas", ds2a.uav()?)?;
        p.set_uav("DS4x", ds4.uav()?)?;
        p.set_uav("DS4xAtlas", ds4a.uav()?)?;
        dispatch(ctx, p, ds2.width.div_ceil(8), ds2.height.div_ceil(8), 1);

        let render = |b: &ShaderBindings, cb: &GpuBuffer, src: &GpuTexture, dst: &GpuTexture, group: u32, slices: u32| -> Result<()> {
            b.set_constant_buffer(names::SSAO, &cb.buffer)?;
            b.set_sampler("LinearSampler", &linear)?;
            b.set_resource("codeTexture0", src.srv()?)?;
            b.set_uav("Occlusion", dst.uav()?)?;
            dispatch(ctx, b, src.width.div_ceil(group), src.height.div_ceil(group), slices);
            Ok(())
        };
        render(&self.render_interleaved, self.constants(rc, 0, &consts[0])?, ds4a, ao4i, 8, 16)?;
        render(&self.render, self.constants(rc, 1, &consts[1])?, ds4, ao4, 16, 1)?;
        render(&self.render_interleaved, self.constants(rc, 2, &consts[2])?, ds2a, ao2i, 8, 16)?;

        let b = &self.blur;
        b.set_constant_buffer(names::SSAO, &self.constants(rc, 3, &consts[3])?.buffer)?;
        b.set_sampler("LinearSampler", &linear)?;
        b.set_resource("codeTexture0", ds4.srv()?)?;
        b.set_resource("codeTexture1", ds2.srv()?)?;
        b.set_resource("codeTexture2", ao4i.srv()?)?;
        b.set_resource("codeTexture3", ao4.srv()?)?;
        b.set_resource("codeTexture4", ao2i.srv()?)?;
        b.set_uav("AoResult", result.uav()?)?;
        // MiniEngine: one thread per 2×2 high-res pixels plus a one-texel border.
        dispatch(ctx, b, ((result.width + 2) >> 1).div_ceil(8), ((result.height + 2) >> 1).div_ceil(8), 1);
        Ok(result)
    }
}

/// Gfx::RenderLightCulling: `light_culling.hlsl` bins lights, probes and forward decals into three R32_UINT volumes
/// (⌈W/64⌉ × ⌈H/64⌉ × 256); groups ⌈tilesX/4⌉ × ⌈tilesY/4⌉ × 1. The preview has none (counts 0).
pub struct LightCullingPass {
    cs: ShaderBindings,
}

impl LightCullingPass {
    pub fn new(rc: &RenderContext) -> Result<LightCullingPass> {
        Ok(LightCullingPass { cs: ShaderBindings::new(&[rc.code_shader(CodeShader::LightCulling)?])? })
    }

    pub fn run(&self, rc: &RenderContext, t: &TargetSet, cull_constants: &ID3D11ShaderResourceView) -> Result<()> {
        let light = t.get(id::LIGHT_CULL)?;
        let b = &self.cs;
        b.set_constant_buffer(names::SCENE, &rc.scene_cb.buffer)?;
        b.set_resource("gCullConstants", cull_constants)?;
        b.set_uav("lightCullResultsOutput", light.uav()?)?;
        b.set_uav("probeCullResultsOutput", t.get(id::PROBE_CULL)?.uav()?)?;
        b.set_uav("forwardDecalCullResultsOutput", t.get(id::DECAL_CULL)?.uav()?)?;
        let (gx, gy) = groups_for(b, light.width, light.height);
        dispatch(&rc.context, b, gx, gy, 1);
        Ok(())
    }
}

/// Gfx::RenderDeferredLighting: `deferred_lighting.hlsl` (8×8 threads) writes exposure-divided radiance into RT33 where
/// the G-buffer has geometry. Its b10 is the identity object with `customInt4s.x = 1` (captured).
pub struct DeferredLightingPass {
    cs: ShaderBindings,
    object_cb: GpuBuffer,
}

/// The G-buffer views deferred lighting reads.
pub struct GBufferViews<'a> {
    pub albedo: &'a ID3D11ShaderResourceView,
    pub normal_gloss: &'a ID3D11ShaderResourceView,
    pub reflectance_occlusion: &'a ID3D11ShaderResourceView,
    pub depth: &'a ID3D11ShaderResourceView,
    pub ssao: &'a ID3D11ShaderResourceView,
}

impl DeferredLightingPass {
    pub fn new(rc: &RenderContext) -> Result<DeferredLightingPass> {
        let object_cb = GpuBuffer::constant(&rc.device, size_of::<ObjectConsts>(), "cb10 deferred lighting")?;
        let mut o = ObjectConsts::IDENTITY;
        o.custom_ints[0] = 1;
        object_cb.update(&rc.context, bytes_of(&o))?;
        Ok(DeferredLightingPass { cs: ShaderBindings::new(&[rc.code_shader(CodeShader::DeferredLighting)?])?, object_cb })
    }

    pub fn run(
        &self,
        rc: &RenderContext,
        lighting: &SceneLighting<'_>,
        g: &GBufferViews<'_>,
        sun_shadow_array: &ID3D11ShaderResourceView,
        lit: &ID3D11UnorderedAccessView,
        size: (u32, u32),
    ) -> Result<()> {
        let b = &self.cs;
        b.set_constant_buffer(names::SCENE, &rc.scene_cb.buffer)?;
        b.set_constant_buffer(names::OBJECT, &self.object_cb.buffer)?;
        b.set_resource("gbufferTextureAlbedo", g.albedo)?;
        b.set_resource("gbufferTextureNormalGloss", g.normal_gloss)?;
        b.set_resource("gbufferTextureReflectanceOcclusion", g.reflectance_occlusion)?;
        b.set_resource("depthTexture", g.depth)?;
        b.set_resource("ssaoTexture", g.ssao)?;
        bind_lighting(rc, b, lighting, sun_shadow_array, None)?;
        b.set_uav("litBuffer", lit)?;
        let (gx, gy) = groups_for(b, size.0, size.1);
        dispatch(&rc.context, b, gx, gy, 1);
        Ok(())
    }

    pub fn unassigned(&self) -> Vec<String> {
        self.cs.unassigned()
    }
}

/// Gfx::PrepareOIT / Gfx::RenderOIT: `oit_compute_uav_clear` zeroes the fragment counts (RT27) and RT29 is cleared to
/// (0,0,0,1); transparent items append fragments through PS UAVs; `oit_compute` composites RT27/RT28 over the lit
/// buffer into RT35.
pub struct OitPass {
    clear: ShaderBindings,
    resolve: ShaderBindings,
}

impl OitPass {
    pub fn new(rc: &RenderContext) -> Result<OitPass> {
        Ok(OitPass {
            clear: ShaderBindings::new(&[rc.code_shader(CodeShader::OitClear)?])?,
            resolve: ShaderBindings::new(&[rc.code_shader(CodeShader::OitResolve)?])?,
        })
    }

    pub fn prepare(&self, rc: &RenderContext, t: &TargetSet) -> Result<()> {
        let head = t.get(id::OIT_HEAD)?;
        self.clear.try_set_constant_buffer(names::SCENE, Some(&rc.scene_cb.buffer))?;
        self.clear.set_uav("oitFragmentCount", head.uav()?)?;
        let (gx, gy) = groups_for(&self.clear, head.width, head.height);
        dispatch(&rc.context, &self.clear, gx, gy, 1);
        // SAFETY: a live RTV of this device.
        unsafe { rc.context.ClearRenderTargetView(t.get(id::OIT_ACCUM)?.rtv()?, &[0.0, 0.0, 0.0, 1.0]) };
        Ok(())
    }

    /// Composites the fragments over `lit` into `output` (RT35).
    pub fn resolve(&self, rc: &RenderContext, t: &TargetSet, lit: &GpuTexture, output: &GpuTexture) -> Result<()> {
        let b = &self.resolve;
        b.try_set_constant_buffer(names::SCENE, Some(&rc.scene_cb.buffer))?;
        b.set_resource("oitFragmentCount", t.get(id::OIT_HEAD)?.srv()?)?;
        b.set_resource("oitFragmentData", t.get(id::OIT_FRAGMENTS)?.srv()?)?;
        b.set_resource("litColorTexture", lit.srv()?)?;
        b.set_resource("oitFallback", t.get(id::OIT_ACCUM)?.srv()?)?;
        b.set_uav("litBuffer", output.uav()?)?;
        let (gx, gy) = groups_for(b, output.width, output.height);
        dispatch(&rc.context, b, gx, gy, 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_rnd_09_hemi_ao_weights_sum_to_one_and_ignore_the_camera() {
        let c = hemi_ao_render(100, 54, 1.0);
        let half = hemi_ao_render(100, 54, 0.5);
        assert!((half.inv_thickness_table[0] * 0.5 - c.inv_thickness_table[0]).abs() < 1e-3);
        let sum: f32 = c.sample_weight_table.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6);
        assert_eq!(c.inv_slice_dimension, [0.01, 1.0 / 54.0]);
        let w = hemi_ao_for_window(1600, 861, 1.0);
        assert_eq!(w[3].step_size, 800.0 / 400.0);
    }
}
