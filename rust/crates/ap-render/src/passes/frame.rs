//! APE's preview frame (`ToolsGfx_PreviewRenderFrame`) in the captured marker order (C# `PreviewFrameRenderer`):
//! sun shadow dynamics (0–2) → back-buffer clear → DS0 clear → prepass (lit-forward opaque + SSS depth) → G-buffer →
//! deferred decals → HemiAO → light culling → HDR clear → sky → emissive and lit-forward opaque → DS0 copy (only with
//! SSS) → deferred lighting → SSS lit + blur → forward decals → OIT (only with transparent draws) → exposure downscale
//! (diagnostics only) → tonemap → SMAA → depth-to-alpha. No bloom, lens flares, volumetrics or distortion (no work in
//! any capture).

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{D3D11_CLEAR_DEPTH, D3D11_CLEAR_STENCIL, ID3D11RenderTargetView, ID3D11ShaderResourceView};

use super::compute::{DeferredLightingPass, GBufferViews, HemiAoPass, LightCullingPass, OitPass};
use super::context::RenderContext;
use super::draw::{DrawItem, ScenePass, Technique, draw_items, draws};
use super::lighting::{SceneLighting, bind_lighting};
use super::post::{DepthToAlphaPass, ExposurePass, SmaaPass, TonemapPass};
use super::scene::{CASCADES, SssPass, SunShadowPass, forward, gbuffer, gbuffer_decals};
use super::stages;
use crate::constants::SceneConsts;
use crate::shaders::ShaderBindings;
use crate::targets::{TargetSet, id};

/// APE's back-buffer and HDR clear colour.
pub const CLEAR_COLOR: [f32; 4] = [0.3, 0.4, 0.5, 0.0];

/// The SRV name under which a transparent shader receives the opaque lit scene (only custom shaders declare it).
pub const SCENE_RESOLVE_NAME: &str = "iResolveScene";

/// One frame's inputs.
pub struct FrameInputs<'a> {
    /// Main-view b9.
    pub scene: SceneConsts,
    /// The three cascade b9s; `None` = no sun (the array is still cleared so t54 is defined).
    pub sun_views: Option<[SceneConsts; 3]>,
    pub items: &'a [DrawItem],
    /// RENDER_STAGE_EMISSIVE_SKY draws.
    pub sky_items: &'a [DrawItem],
    pub lighting: SceneLighting<'a>,
    /// The 8-bit output (APE's window back buffer).
    pub output: &'a ID3D11RenderTargetView,
    /// Model coverage into the output's alpha (APE's post-SMAA draw). Off for a composited viewport.
    pub depth_to_alpha: bool,
}

pub struct FrameRenderer {
    pub shadow: SunShadowPass,
    ssao: HemiAoPass,
    light_culling: LightCullingPass,
    deferred: DeferredLightingPass,
    oit: OitPass,
    sss: SssPass,
    exposure: ExposurePass,
    tonemap: TonemapPass,
    smaa: SmaaPass,
    depth_to_alpha: DepthToAlphaPass,
}

impl FrameRenderer {
    pub fn new(rc: &RenderContext) -> Result<FrameRenderer> {
        Ok(FrameRenderer {
            shadow: SunShadowPass::new(rc)?,
            ssao: HemiAoPass::new(rc)?,
            light_culling: LightCullingPass::new(rc)?,
            deferred: DeferredLightingPass::new(rc)?,
            oit: OitPass::new(rc)?,
            sss: SssPass::new(rc)?,
            exposure: ExposurePass::new(rc)?,
            tonemap: TonemapPass::new(rc)?,
            smaa: SmaaPass::new(rc)?,
            depth_to_alpha: DepthToAlphaPass::new(rc)?,
        })
    }

    /// tan(half the vertical fov) for HemiAO's thickness (Radiant's `TanHalfFovH`); 1 (the default) is Apex's preview.
    pub fn set_ao_tan_half_fov(&self, tan_half_fov: f32) {
        self.ssao.set_tan_half_fov(tan_half_fov);
    }

    /// Draws one frame at `t`'s size. `pass_done` (diagnostics) hears each pass's marker name; while it is given, the
    /// steps that can't change the image run too (exposure downscale, and OIT without transparent draws).
    pub fn render(&self, rc: &RenderContext, t: &TargetSet, f: &FrameInputs<'_>, mut pass_done: Option<&mut dyn FnMut(&str)>) -> Result<()> {
        rc.begin_frame();
        let result = self.frame(rc, t, f, &mut pass_done);
        rc.end_frame();
        result
    }

    #[allow(clippy::too_many_lines)]
    fn frame(&self, rc: &RenderContext, t: &TargetSet, f: &FrameInputs<'_>, pass_done: &mut Option<&mut dyn FnMut(&str)>) -> Result<()> {
        let diagnostics = pass_done.is_some();
        let mut done = |name: &str| {
            if let Some(p) = pass_done.as_mut() {
                p(name);
            }
        };
        let ctx = &rc.context;
        let (w, h) = (t.width, t.height);
        rc.upload_scene(&f.scene)?;

        // sun shadow dynamics (0..2)
        for i in 0..CASCADES {
            match &f.sun_views {
                Some(views) => self.shadow.render_cascade(rc, f.items, &views[i], i)?,
                None => self.shadow.render_cascade(rc, &[], &f.scene, i)?,
            };
        }
        done("sun shadow dynamics");

        let depth = t.scene_depth()?;
        let hdr = t.get(id::HDR)?;
        // SAFETY: live views of this device.
        unsafe {
            ctx.ClearRenderTargetView(f.output, &CLEAR_COLOR);
            // Prepass lists: DS0 cleared first (depth 0, stencil 0: reversed Z).
            ctx.ClearDepthStencilView(depth.dsv()?, D3D11_CLEAR_DEPTH.0 | D3D11_CLEAR_STENCIL.0, 0.0, 0);
        }
        forward(rc, t, f.items, Technique::LitPrepass, stages::prepass(), None)?;
        forward(rc, t, f.items, Technique::SssPrepass, stages::prepass(), None)?;
        done("Prepass");

        gbuffer(rc, t, f.items)?;
        done("RENDER_STAGE_LIT_DEFERRED_OPAQUE");
        if gbuffer_decals(rc, t, f.items)? > 0 {
            done("RENDER_STAGE_LIT_DEFERRED_DECAL");
        }

        let ao = self.ssao.run(rc, t, depth.srv()?)?;
        done("Gfx::RenderSSAO_HemiAO");
        let cull_constants = f.lighting.unused.cull_constants.srv.clone();
        if let Some(cc) = &cull_constants {
            self.light_culling.run(rc, t, cc)?;
        }
        done("Gfx::RenderLightCulling");

        // SAFETY: a live RTV of this device.
        unsafe { ctx.ClearRenderTargetView(hdr.rtv()?, &CLEAR_COLOR) };
        forward(rc, t, f.sky_items, Technique::Emissive, stages::sky(), None)?;
        done("RENDER_STAGE_EMISSIVE_SKY");

        let sun_array = self.shadow.srv()?;
        let cull: [&ID3D11ShaderResourceView; 3] = [t.get(id::LIGHT_CULL)?.srv()?, t.get(id::PROBE_CULL)?.srv()?, t.get(id::DECAL_CULL)?.srv()?];
        let bind_lit = |b: &ShaderBindings| bind_lighting(rc, b, &f.lighting, sun_array, Some(cull));
        forward(rc, t, f.items, Technique::Emissive, stages::opaque(), None)?;
        forward(rc, t, f.items, Technique::Lit, stages::opaque(), Some(&bind_lit))?;
        // Only the SSS stage reads the DS0 copy (t43); APE's RT33 → RT34 copy here is cleared before use and read by
        // nothing else.
        let sss = draws(f.items, Technique::Sss);
        let depth_copy = if sss { Some(t.scene_depth_copy()?) } else { None };
        if let Some(copy) = depth_copy {
            // SAFETY: same-size, same-format live resources.
            unsafe { ctx.CopyResource(&copy.resource, &depth.resource) };
        }

        let (albedo, normal, refl) = (t.get(id::GBUFFER_ALBEDO)?, t.get(id::GBUFFER_NORMAL_GLOSS)?, t.get(id::GBUFFER_REFLECTANCE_OCCLUSION)?);
        let g = GBufferViews { albedo: albedo.srv()?, normal_gloss: normal.srv()?, reflectance_occlusion: refl.srv()?, depth: depth.srv()?, ssao: ao.srv()? };
        self.deferred.run(rc, &f.lighting, &g, sun_array, hdr.uav()?, (w, h))?;
        done("Gfx::RenderDeferredLighting");

        if let Some(copy) = depth_copy
            && self.sss.render(rc, t, f.items, &bind_lit, copy.srv()?, ao.srv()?)? > 0
        {
            done("SSS Blur");
        }
        if forward(rc, t, f.items, Technique::LitDecal, stages::opaque(), Some(&bind_lit))? > 0 {
            done("RENDER_STAGE_LIT_FORWARD_DECAL");
        }

        // Without transparent draws the counts stay zero and oit_compute only copies RT33 into RT35, so post reads RT33
        // directly. Diagnostics get APE's full sequence.
        let mut resolved = hdr;
        if diagnostics || draws(f.items, Technique::Oit) {
            let scene_resolve = if f.items.iter().any(|i| i.pass(Technique::Oit).is_some_and(|p| p.bindings.uses(SCENE_RESOLVE_NAME))) {
                let copy = t.scene_resolve()?;
                // SAFETY: mip 0 of a same-format texture; GenerateMips on its own SRV.
                unsafe {
                    ctx.CopySubresourceRegion(&copy.resource, 0, 0, 0, 0, &hdr.resource, 0, None);
                    ctx.GenerateMips(copy.srv()?);
                }
                Some(copy.srv()?.clone())
            } else {
                None
            };
            self.oit.prepare(rc, t)?;
            let (head, frags) = (t.get(id::OIT_HEAD)?.uav()?.clone(), t.get(id::OIT_FRAGMENTS)?.uav()?.clone());
            let bind_oit = |b: &ShaderBindings| -> Result<()> {
                bind_lit(b)?;
                b.try_set_uav("gOITFragmentCount", Some(&head), u32::MAX)?;
                b.try_set_uav("gOITFragmentData", Some(&frags), u32::MAX)?;
                b.try_set_resource(SCENE_RESOLVE_NAME, scene_resolve.as_ref())?;
                Ok(())
            };
            let accum = t.get(id::OIT_ACCUM)?;
            draw_items(
                rc,
                f.items,
                &ScenePass {
                    technique: Technique::Oit,
                    scene_cb: &rc.scene_cb,
                    rtvs: &[accum.rtv()?],
                    dsv: Some(depth.dsv()?),
                    size: (w, h),
                    stage: stages::transparent(),
                    bind: Some(&bind_oit),
                    cascade: None,
                },
            )?;
            resolved = t.get(id::HDR_RESOLVED)?;
            self.oit.resolve(rc, t, hdr, resolved)?;
            done("Gfx::RenderOIT");
        }

        if diagnostics {
            self.exposure.run(rc, t, resolved.srv()?)?;
            done("ExposureDownscale");
        }
        let ldr = self.tonemap.run(rc, t, resolved.srv()?)?;
        done("TonemapLUT");
        self.smaa.run(rc, t, ldr, f.output)?;
        done("SMAA");
        if f.depth_to_alpha {
            self.depth_to_alpha.run(rc, depth.srv()?, f.output, (w, h), None)?;
        }
        done("DepthToAlpha");
        Ok(())
    }
}
