//! The scene stages (C# `SunShadowPass`, `GBufferPass`, `ForwardPass`, `SssPass`).

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{D3D11_CLEAR_DEPTH, D3D11_CLEAR_STENCIL, ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_D16_UNORM};

use super::context::RenderContext;
use super::draw::{DrawItem, DrawRange, ScenePass, Technique, draw_items, draws};
use super::stages;
use crate::constants::{ObjectConsts, SceneConsts, names};
use crate::gpu::{GpuBuffer, GpuTexture, TargetDesc, TextureKind, bytes_of};
use crate::scene::scene_2d;
use crate::shaders::{CodeShader, ShaderBindings};
use crate::states::code_samplers;
use crate::targets::{TargetSet, id};

pub const CASCADES: usize = 3;
pub const SHADOW_RESOLUTION: u32 = 1024;

/// What a cascade slice was last drawn from: its view and draws (pass, mesh, range, object).
#[derive(Clone, PartialEq)]
struct CascadeInputs {
    view: Vec<u8>,
    draws: Vec<(usize, usize, DrawRange, Vec<u8>)>,
}

/// "sun shadow dynamics (0..2)" (`Gfx_RenderSunShadows` 0x14060fe10): three orthographic cascades drawn with each
/// item's "build shadowmap depth" into lighting RT2 (R16_UNORM 1024² × 3, the shader writes depth to colour) over a
/// shared D16 depth. Per cascade: clear the slice to (0,0,0,1) and the depth to 0, upload its b9, draw. The array is
/// t54 `gSunShadowmapArray`.
pub struct SunShadowPass {
    pub array: GpuTexture,
    depth: GpuTexture,
    slices: [ID3D11RenderTargetView; CASCADES],
    rendered: RefCell<[Option<CascadeInputs>; CASCADES]>,
}

impl SunShadowPass {
    pub fn new(rc: &RenderContext) -> Result<SunShadowPass> {
        let mut a = TargetDesc::new(DXGI_FORMAT_R16_TYPELESS, SHADOW_RESOLUTION, SHADOW_RESOLUTION);
        a.rtv = DXGI_FORMAT_R16_UNORM;
        a.srv = DXGI_FORMAT_R16_UNORM;
        a.kind = TextureKind::Texture2DArray;
        a.depth_or_array = 3;
        let array = GpuTexture::target(&rc.device, &a, "lighting RT2 sun shadow cascades")?;
        let mut d = TargetDesc::new(DXGI_FORMAT_R16_TYPELESS, SHADOW_RESOLUTION, SHADOW_RESOLUTION);
        d.dsv = DXGI_FORMAT_D16_UNORM;
        let depth = GpuTexture::target(&rc.device, &d, "sun shadow depth D16")?;
        let slices = [
            array.slice_rtv(&rc.device, DXGI_FORMAT_R16_UNORM, 0)?,
            array.slice_rtv(&rc.device, DXGI_FORMAT_R16_UNORM, 1)?,
            array.slice_rtv(&rc.device, DXGI_FORMAT_R16_UNORM, 2)?,
        ];
        Ok(SunShadowPass { array, depth, slices, rendered: RefCell::new([None, None, None]) })
    }

    pub fn srv(&self) -> Result<&ID3D11ShaderResourceView> {
        self.array.srv()
    }

    /// One "sun shadow dynamics (i)". Skipped when the view and the cascade's draws are those the slice was last drawn
    /// from (it still holds that). Draws with bones are never skipped (their buffer changes in place).
    pub fn render_cascade(&self, rc: &RenderContext, items: &[DrawItem], view: &SceneConsts, cascade: usize) -> Result<usize> {
        let inputs = capture(items, view, cascade);
        if let Some(i) = &inputs
            && self.rendered.borrow()[cascade].as_ref() == Some(i)
        {
            return Ok(i.draws.len());
        }
        let ctx = &rc.context;
        // SAFETY: live views of this device.
        unsafe {
            ctx.ClearRenderTargetView(&self.slices[cascade], &[0.0, 0.0, 0.0, 1.0]);
            ctx.ClearDepthStencilView(self.depth.dsv()?, D3D11_CLEAR_DEPTH.0 | D3D11_CLEAR_STENCIL.0, 0.0, 0);
        }
        rc.shadow_scene_cb.update(ctx, bytes_of(view))?;
        let n = draw_items(
            rc,
            items,
            &ScenePass {
                technique: Technique::ShadowDepth,
                scene_cb: &rc.shadow_scene_cb,
                rtvs: &[&self.slices[cascade]],
                dsv: Some(self.depth.dsv()?),
                size: (SHADOW_RESOLUTION, SHADOW_RESOLUTION),
                stage: stages::sun_shadow(),
                bind: None,
                cascade: Some(cascade),
            },
        )?;
        self.rendered.borrow_mut()[cascade] = inputs;
        Ok(n)
    }
}

/// The cascade's inputs, or `None` when one of its draws has bones.
fn capture(items: &[DrawItem], view: &SceneConsts, cascade: usize) -> Option<CascadeInputs> {
    let mut draws = Vec::new();
    for item in items {
        if item.shadow_mask & (1 << cascade) == 0 {
            continue;
        }
        let Some(pass) = item.pass(Technique::ShadowDepth) else { continue };
        if item.bones.is_some() {
            return None;
        }
        draws.push((Rc::as_ptr(pass) as usize, Rc::as_ptr(&item.mesh) as usize, item.shadow_range(cascade).unwrap_or(item.range), bytes_of(&item.object).to_vec()));
    }
    Some(CascadeInputs { view: bytes_of(view).to_vec(), draws })
}

/// RENDER_STAGE_LIT_DEFERRED_OPAQUE (`Gfx_RenderSceneGBuffer`): every item's "gbuffer" into MRT (RT0 albedo sRGB, RT2
/// normal/gloss, RT1 reflectance/occlusion, in that order) with DS0, depth GREATER_EQUAL, stencil 255 where drawn.
pub fn gbuffer(rc: &RenderContext, t: &TargetSet, items: &[DrawItem]) -> Result<usize> {
    let (albedo, normal, refl, depth) = (t.get(id::GBUFFER_ALBEDO)?, t.get(id::GBUFFER_NORMAL_GLOSS)?, t.get(id::GBUFFER_REFLECTANCE_OCCLUSION)?, t.scene_depth()?);
    draw_items(
        rc,
        items,
        &ScenePass {
            technique: Technique::Gbuffer,
            scene_cb: &rc.scene_cb,
            rtvs: &[albedo.rtv()?, normal.rtv()?, refl.rtv()?],
            dsv: Some(depth.dsv()?),
            size: (albedo.width, albedo.height),
            stage: stages::gbuffer(),
            bind: None,
            cascade: None,
        },
    )
}

/// "GBuffer Decal" (RENDER_STAGE_LIT_DEFERRED_DECAL), only with a deferred decal: normal/gloss is copied into RT3, read
/// as t55 `gResolvedNormalTexture`; the decals' "gbuffer" blends into the same MRT with DS0 read-only, sampled at t43.
pub fn gbuffer_decals(rc: &RenderContext, t: &TargetSet, items: &[DrawItem]) -> Result<usize> {
    if !draws(items, Technique::GbufferDecal) {
        return Ok(0);
    }
    let (albedo, normal, refl, depth) = (t.get(id::GBUFFER_ALBEDO)?, t.get(id::GBUFFER_NORMAL_GLOSS)?, t.get(id::GBUFFER_REFLECTANCE_OCCLUSION)?, t.scene_depth()?);
    let resolved = t.get(id::GBUFFER_EXTRA)?;
    // SAFETY: same-size, same-format live resources.
    unsafe { rc.context.CopyResource(&resolved.resource, &normal.resource) };
    let (resolved_srv, depth_srv) = (resolved.srv()?, depth.srv()?);
    let bind = |b: &ShaderBindings| -> Result<()> {
        b.try_set_resource("gResolvedNormalTexture", Some(resolved_srv))?;
        b.try_set_resource("gDepthTexture", Some(depth_srv))?;
        Ok(())
    };
    draw_items(
        rc,
        items,
        &ScenePass {
            technique: Technique::GbufferDecal,
            scene_cb: &rc.scene_cb,
            rtvs: &[albedo.rtv()?, normal.rtv()?, refl.rtv()?],
            dsv: Some(t.scene_depth_read_only()?),
            size: (albedo.width, albedo.height),
            stage: stages::gbuffer(),
            bind: Some(&bind),
            cascade: None,
        },
    )
}

/// A forward stage into the HDR lit buffer RT33 with DS0.
pub fn forward(
    rc: &RenderContext,
    t: &TargetSet,
    items: &[DrawItem],
    technique: Technique,
    stage: super::draw::StageState,
    bind: Option<super::draw::BindFn<'_>>,
) -> Result<usize> {
    let hdr = t.get(id::HDR)?;
    draw_items(
        rc,
        items,
        &ScenePass {
            technique,
            scene_cb: &rc.scene_cb,
            rtvs: &[hdr.rtv()?],
            dsv: Some(t.scene_depth()?.dsv()?),
            size: (hdr.width, hdr.height),
            stage,
            bind,
            cascade: None,
        },
    )
}

/// cb10 of both SSS blurs (sub_1404A35D0 with the preview's tanHalfFov 1 and aspect 16/9): identity world and
/// `customFloat4s[0] = (0.4 · 0.5 / 1, 10, 1 / (16/9), 1 / (2 · ln 2))`.
pub fn sss_blur_object() -> ObjectConsts {
    let mut c = ObjectConsts::IDENTITY;
    c.custom_float4s[0] = [0.2, 10.0, 0.5625, 1.0 / 2f32.ln() / 2.0];
    c
}

/// RENDER_STAGE_LIT_FORWARD_SSS_OPAQUE + "SSS Blur" (`Gfx_RenderSceneLighting`): subsurface-scattering materials
/// (render class 4, `skin_*`) aren't in the G-buffer. Their "depth prepass" runs before it; after deferred lighting:
/// RT34/RT35 and DS0's stencil are cleared, the "lit" technique draws MRT RT33 (lit), RT34 (diffuse to scatter), RT0
/// (albedo: the blur's mask) stamping stencil 255, reading t43 (the DS0 copy) and t58 (SSAO); then `skin_hblur`
/// RT34 → RT35 (One/Zero) and `skin_vblur` RT35 → RT33 (One/One), both under stencil EQUAL 255 with DS0 read-only.
pub struct SssPass {
    hblur: ShaderBindings,
    vblur: ShaderBindings,
    blur_object_cb: GpuBuffer,
    blur_scene_cb: GpuBuffer,
}

impl SssPass {
    pub fn new(rc: &RenderContext) -> Result<SssPass> {
        let vs = rc.code_shader(CodeShader::SkinBlurVs)?;
        let blur_object_cb = GpuBuffer::constant(&rc.device, size_of::<ObjectConsts>(), "cb10 sss blur")?;
        blur_object_cb.update(&rc.context, bytes_of(&sss_blur_object()))?;
        Ok(SssPass {
            hblur: ShaderBindings::new(&[vs.clone(), rc.code_shader(CodeShader::SkinHBlurPs)?])?,
            vblur: ShaderBindings::new(&[vs, rc.code_shader(CodeShader::SkinVBlurPs)?])?,
            blur_object_cb,
            blur_scene_cb: GpuBuffer::constant(&rc.device, size_of::<SceneConsts>(), "cb9 2d")?,
        })
    }

    /// The SSS stage after deferred lighting; `bind_lighting` adds the lit-forward code resources. Nothing happens
    /// without SSS surfaces.
    pub fn render(
        &self,
        rc: &RenderContext,
        t: &TargetSet,
        items: &[DrawItem],
        bind_lighting: &dyn Fn(&ShaderBindings) -> Result<()>,
        depth_copy: &ID3D11ShaderResourceView,
        ssao: &ID3D11ShaderResourceView,
    ) -> Result<usize> {
        if !draws(items, Technique::Sss) {
            return Ok(0);
        }
        let ctx = &rc.context;
        let (lit, diffuse, blurred, albedo, depth) = (t.get(id::HDR)?, t.get(id::HDR_COPY)?, t.get(id::HDR_RESOLVED)?, t.get(id::GBUFFER_ALBEDO)?, t.scene_depth()?);
        // SAFETY: live views of this device.
        unsafe {
            ctx.ClearRenderTargetView(diffuse.rtv()?, &[0.0; 4]);
            ctx.ClearRenderTargetView(blurred.rtv()?, &[0.0; 4]);
            ctx.ClearDepthStencilView(depth.dsv()?, D3D11_CLEAR_STENCIL.0, 0.0, 0);
        }
        let bind = |b: &ShaderBindings| -> Result<()> {
            bind_lighting(b)?;
            b.try_set_resource("gDepthTexture", Some(depth_copy))?;
            b.try_set_resource("gSSAOTexture", Some(ssao))?;
            Ok(())
        };
        let n = draw_items(
            rc,
            items,
            &ScenePass {
                technique: Technique::Sss,
                scene_cb: &rc.scene_cb,
                rtvs: &[lit.rtv()?, diffuse.rtv()?, albedo.rtv()?],
                dsv: Some(depth.dsv()?),
                size: (lit.width, lit.height),
                stage: stages::sss_lit(),
                bind: Some(&bind),
                cascade: None,
            },
        )?;
        self.blur_scene_cb.update(ctx, bytes_of(&scene_2d(&rc.scene())))?;
        let point = rc.states.sampler(code_samplers::POST_POINT_CLAMP)?;
        let read_only = t.scene_depth_read_only()?;
        for (b, source, target, blend) in [(&self.hblur, diffuse, blurred, stages::sss_hblur_blend()), (&self.vblur, blurred, lit, stages::sss_vblur_blend())] {
            b.try_set_constant_buffer(names::SCENE, Some(&self.blur_scene_cb.buffer))?;
            b.try_set_constant_buffer(names::OBJECT, Some(&self.blur_object_cb.buffer))?;
            b.set_resource("colorTex", source.srv()?)?;
            b.set_resource("depthTex", depth.srv()?)?;
            b.set_resource("albedoTex", albedo.srv()?)?;
            b.set_sampler("PointSampler", &point)?;
            rc.quad.draw(rc, b, &[target.rtv()?], lit.width, lit.height, Some(read_only), blend, stages::SSS_BLUR_DEPTH_STENCIL, 255)?;
        }
        Ok(n)
    }
}
