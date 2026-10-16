//! Post-processing (C# `PostPasses`): exposure downscale (diagnostics), the tonemap LUT, SMAA 1x and
//! depth-to-alpha.

use std::cell::Cell;

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11DepthStencilView, ID3D11RenderTargetView, ID3D11ShaderResourceView};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM};
use windows::core::Interface;

use super::context::RenderContext;
use super::smaa_luts::{AREA_HEIGHT, AREA_WIDTH, SEARCH_HEIGHT, SEARCH_WIDTH, area, search};
use crate::constants::names;
use crate::gpu::{GpuTexture, TextureData};
use crate::shaders::{CodeShader, ShaderBindings};
use crate::states::{BLEND_REPLACE, DEPTH_DISABLED, WRITE_A, code_samplers};
use crate::targets::{TargetSet, id};

fn pipeline(rc: &RenderContext, vs: CodeShader, ps: CodeShader) -> Result<ShaderBindings> {
    ShaderBindings::new(&[rc.code_shader(vs)?, rc.code_shader(ps)?])
}

/// ExposureDownscale: eight quads halving the HDR frame into RT36 (½) … RT43 (1/256), the first with
/// `bloom_downsample` [USE_LOG_DOWNSAMPLE]. APE reads RT40 back for statistics the preview never applies, so the
/// chain can't change the image; it runs only for diagnostics.
pub struct ExposurePass {
    log: ShaderBindings,
    plain: ShaderBindings,
}

impl ExposurePass {
    pub const LEVELS: usize = 8;

    pub fn new(rc: &RenderContext) -> Result<ExposurePass> {
        let vs = rc.code_shader(CodeShader::ExposureLogVs)?;
        Ok(ExposurePass {
            log: ShaderBindings::new(&[vs.clone(), rc.code_shader(CodeShader::ExposureLogPs)?])?,
            plain: ShaderBindings::new(&[vs, rc.code_shader(CodeShader::ExposurePs)?])?,
        })
    }

    pub fn run(&self, rc: &RenderContext, t: &TargetSet, hdr: &ID3D11ShaderResourceView) -> Result<()> {
        let sampler = rc.states.sampler(code_samplers::POST_BILINEAR_CLAMP)?;
        let mut src = hdr.clone();
        for i in 0..Self::LEVELS {
            let b = if i == 0 { &self.log } else { &self.plain };
            let dst = t.get(id::EXPOSURE_CHAIN_FIRST + i)?;
            b.try_set_constant_buffer(names::SCENE, Some(&rc.scene_for_target(dst.width, dst.height)?.buffer))?;
            b.set_resource("inputTexture", &src)?;
            b.set_sampler("bilinearClamp", &sampler)?;
            rc.quad.draw_plain(rc, b, &[dst.rtv()?], dst.width, dst.height)?;
            src = dst.srv()?.clone();
        }
        Ok(())
    }
}

/// TonemapLUT: HDR → RT30 R8G8B8A8 with alpha = luma for SMAA. Preview bindings: b10 the post object (LUT off), b13
/// the preview defaults, t1 bloom 1×1 black, t2 lens flare RT55 cleared black, t3 LUT 1×1 white.
pub struct TonemapPass {
    b: ShaderBindings,
    /// The RT55 cleared last (nothing draws into it, so it keeps its clear until the set changes).
    cleared_flare: Cell<usize>,
}

impl TonemapPass {
    pub fn new(rc: &RenderContext) -> Result<TonemapPass> {
        Ok(TonemapPass { b: pipeline(rc, CodeShader::TonemapVs, CodeShader::TonemapPs)?, cleared_flare: Cell::new(0) })
    }

    pub fn run<'t>(&self, rc: &RenderContext, t: &'t TargetSet, hdr: &ID3D11ShaderResourceView) -> Result<&'t GpuTexture> {
        let flare = t.get(id::LENS_FLARE)?;
        let key = flare.resource.as_raw() as usize;
        if self.cleared_flare.get() != key {
            // SAFETY: a live RTV of this device.
            unsafe { rc.context.ClearRenderTargetView(flare.rtv()?, &[0.0, 0.0, 0.0, 1.0]) };
            self.cleared_flare.set(key);
        }
        let output = t.get(id::TONEMAP_OUTPUT)?;
        let b = &self.b;
        b.set_constant_buffer(names::OBJECT, &rc.post_object_cb.buffer)?;
        b.set_constant_buffer(names::POST_FX, &rc.post_fx_cb.buffer)?;
        b.set_resource("frameBuffer", hdr)?;
        b.set_resource("bloomTexture", rc.black.srv()?)?;
        b.set_resource("lensFlareTexture", flare.srv()?)?;
        b.set_resource("lutTexture", rc.white.srv()?)?;
        b.set_sampler("bilinearClamp", &rc.states.sampler(code_samplers::POST_BILINEAR_CLAMP)?)?;
        rc.quad.draw_plain(rc, b, &[output.rtv()?], output.width, output.height)?;
        Ok(output)
    }
}

/// SMAA 1x: luma edges of RT30 into RT31, blend weights into RT32 with the area and search tables, then neighbourhood
/// blending into the output. RT31/RT32 are cleared to (0,0,0,1) first.
pub struct SmaaPass {
    edges: ShaderBindings,
    weights: ShaderBindings,
    blend: ShaderBindings,
    area: GpuTexture,
    search: GpuTexture,
}

impl SmaaPass {
    pub fn new(rc: &RenderContext) -> Result<SmaaPass> {
        Ok(SmaaPass {
            edges: pipeline(rc, CodeShader::SmaaEdgeVs, CodeShader::SmaaEdgePs)?,
            weights: pipeline(rc, CodeShader::SmaaWeightsVs, CodeShader::SmaaWeightsPs)?,
            blend: pipeline(rc, CodeShader::SmaaBlendVs, CodeShader::SmaaBlendPs)?,
            area: GpuTexture::from_data(&rc.device, &TextureData::single_2d(DXGI_FORMAT_R8G8_UNORM, AREA_WIDTH, AREA_HEIGHT, area()), None, "SMAA areaTex")?,
            search: GpuTexture::from_data(&rc.device, &TextureData::single_2d(DXGI_FORMAT_R8_UNORM, SEARCH_WIDTH, SEARCH_HEIGHT, search()), None, "SMAA searchTex")?,
        })
    }

    pub fn run(&self, rc: &RenderContext, t: &TargetSet, colour: &GpuTexture, output: &ID3D11RenderTargetView) -> Result<()> {
        let (w, h) = (t.width, t.height);
        let linear = rc.states.sampler(code_samplers::POST_BILINEAR_CLAMP)?;
        let point = rc.states.sampler(code_samplers::POST_POINT_CLAMP)?;
        let (edges, weights) = (t.get(id::SMAA_EDGES)?, t.get(id::SMAA_BLEND_WEIGHTS)?);
        let scene = Some(&rc.scene_cb.buffer);

        // SAFETY: a live RTV of this device.
        unsafe { rc.context.ClearRenderTargetView(edges.rtv()?, &[0.0, 0.0, 0.0, 1.0]) };
        self.edges.try_set_constant_buffer(names::SCENE, scene)?;
        self.edges.set_resource("colorTexGamma", colour.srv()?)?;
        self.edges.set_sampler("LinearSampler", &linear)?;
        rc.quad.draw_plain(rc, &self.edges, &[edges.rtv()?], w, h)?;

        // SAFETY: as above.
        unsafe { rc.context.ClearRenderTargetView(weights.rtv()?, &[0.0, 0.0, 0.0, 1.0]) };
        self.weights.try_set_constant_buffer(names::SCENE, scene)?;
        self.weights.set_resource("edgesTex", edges.srv()?)?;
        self.weights.set_resource("areaTex", self.area.srv()?)?;
        self.weights.set_resource("searchTex", self.search.srv()?)?;
        self.weights.set_sampler("LinearSampler", &linear)?;
        self.weights.set_sampler("PointSampler", &point)?;
        rc.quad.draw_plain(rc, &self.weights, &[weights.rtv()?], w, h)?;

        self.blend.try_set_constant_buffer(names::SCENE, scene)?;
        self.blend.set_resource("blendTex", weights.srv()?)?;
        self.blend.set_resource("colorTex", colour.srv()?)?;
        self.blend.set_sampler("LinearSampler", &linear)?;
        rc.quad.draw_plain(rc, &self.blend, &[output], w, h)
    }
}

/// `depth_test_to_alpha`, drawn right after SMAA with colour mask A: model coverage into the back buffer's alpha (APE's
/// widget reads it; the composited viewport keeps it off).
pub struct DepthToAlphaPass {
    b: ShaderBindings,
}

impl DepthToAlphaPass {
    pub fn new(rc: &RenderContext) -> Result<DepthToAlphaPass> {
        Ok(DepthToAlphaPass { b: pipeline(rc, CodeShader::DepthToAlphaVs, CodeShader::DepthToAlphaPs)? })
    }

    pub fn run(&self, rc: &RenderContext, depth: &ID3D11ShaderResourceView, output: &ID3D11RenderTargetView, size: (u32, u32), dsv: Option<&ID3D11DepthStencilView>) -> Result<()> {
        self.b.try_set_constant_buffer(names::OBJECT, Some(&rc.object_cb.buffer))?;
        self.b.set_resource("depthTexture", depth)?;
        rc.quad.draw(rc, &self.b, &[output], size.0, size.1, dsv, WRITE_A, DEPTH_DISABLED, 255)
    }
}

/// The blend of a plain fullscreen pass.
pub const PLAIN_BLEND: u32 = BLEND_REPLACE;
