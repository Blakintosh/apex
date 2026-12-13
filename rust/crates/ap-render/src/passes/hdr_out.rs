//! HDR output (not APE's: the game's own post chain ends in an 8-bit picture). The frame is drawn as ever into an
//! 8-bit target of this pass's own, tonemap, SMAA and overlays included, and this pass then writes the display's
//! picture into a 16-bit float scRGB target (linear Rec. 709, 1.0 = 80 nits) from two things: that SDR picture and
//! the HDR lit buffer the tonemap read.
//!
//! The game's tonemap follows scene luminance one to one around mid-grey and bends away above it (measured on a
//! frame: scene 0.18 comes out 0.18 linear, 0.45 comes out 0.35, 0.89 comes out 0.50), which is where an 8-bit
//! picture has to make room for highlights. So up to mid-tones the HDR picture is the SDR picture exactly, at the
//! display's SDR white; above them a pixel takes the luminance the scene has, and its colour from the scene rather
//! than from what the tonemap bleached it to; and what would pass the display's peak is rolled off under it. With
//! nothing brighter than SDR white in view the two pictures are the same.

use std::cell::RefCell;

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use super::quad::viewport;
use crate::shaders::compile_inline;

/// Where the SDR picture starts giving way to the scene's own luminance, and where it has given way (SDR linear
/// luminance, 1 = SDR white): from the tonemap's mid-grey crossing to where its shoulder has taken half a stop.
const BLEND_FROM: f32 = 0.18;
const BLEND_TO: f32 = 0.5;

const SOURCE: &str = "
Texture2D sdrPicture : register(t0);
Texture2D sceneHdr : register(t1);
SamplerState pointClamp : register(s0);
cbuffer HdrOut : register(b0) { float paperWhite; float peak; float blendFrom; float blendTo; float sceneShare; float3 unused; };

struct P { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

P vs(uint id : SV_VertexID) {
    P p;
    p.uv = float2((id << 1) & 2, id & 2);
    p.pos = float4(p.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float3 toLinear(float3 c) {
    return lerp(c / 12.92, pow(abs((c + 0.055) / 1.055), 2.4), step(0.04045, c));
}

float4 ps(P p) : SV_Target {
    const float3 luma = float3(0.2126, 0.7152, 0.0722);
    float3 sdr = toLinear(sdrPicture.SampleLevel(pointClamp, p.uv, 0).rgb);
    float3 scene = max(sceneHdr.SampleLevel(pointClamp, p.uv, 0).rgb, 0);
    float ls = dot(sdr, luma);
    float lh = dot(scene, luma);
    // Bright in the SDR picture, and brighter still in the scene: the scene's luminance, and its colour.
    // `sceneShare` is 1 but while a loader covers the picture: what it covers is the SDR picture's alone.
    float t = smoothstep(blendFrom, blendTo, ls) * step(ls, lh) * sceneShare;
    float target = lerp(ls, lh, t);
    float3 fromSdr = sdr * (target / max(ls, 1e-5));
    float3 fromScene = scene * (target / max(lh, 1e-5));
    float3 c = lerp(fromSdr, fromScene, t);
    // In units of SDR white; anything over three quarters of what the display can show is eased in under its peak.
    float most = max(peak / paperWhite, 1.0);
    float knee = 0.75 * most;
    float l = dot(c, luma);
    if (l > knee) {
        float over = l - knee;
        float room = most - knee;
        c *= (knee + room * over / (over + room)) / l;
    }
    return float4(c * (paperWhite / 80.0), 1);
}";

/// The pass's constant buffer.
#[repr(C)]
#[derive(Clone, Copy)]
struct Consts {
    paper_white: f32,
    peak: f32,
    blend_from: f32,
    blend_to: f32,
    scene_share: f32,
    unused: [f32; 3],
}

/// The 8-bit target the frame is drawn into before this pass, at the frame's size.
struct SdrTarget {
    size: (u32, u32),
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

pub struct HdrOutPass {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    consts: ID3D11Buffer,
    depth: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
    sdr: RefCell<Option<SdrTarget>>,
}

impl HdrOutPass {
    pub fn new(device: &ID3D11Device) -> Result<HdrOutPass> {
        let vs_code = compile_inline(SOURCE, "vs", "vs_5_0")?;
        let ps_code = compile_inline(SOURCE, "ps", "ps_5_0")?;
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let consts_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Consts>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO, DepthFunc: D3D11_COMPARISON_ALWAYS, ..Default::default() };
        let raster_desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
        let (mut vs, mut ps, mut sampler, mut consts, mut depth, mut raster) = (None, None, None, None, None, None);
        // SAFETY: valid bytecode and descriptors; the out-parameters are valid.
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            device.CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
            device.CreateBuffer(&consts_desc, None, Some(&mut consts))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(HdrOutPass {
            vs: vs.context("vs")?,
            ps: ps.context("ps")?,
            sampler: sampler.context("sampler")?,
            consts: consts.context("constants")?,
            depth: depth.context("depth")?,
            raster: raster.context("raster")?,
            sdr: RefCell::new(None),
        })
    }

    /// The 8-bit target to draw the frame into (made again when the size changes).
    pub fn sdr_target(&self, device: &ID3D11Device, size: (u32, u32)) -> Result<ID3D11RenderTargetView> {
        let mut sdr = self.sdr.borrow_mut();
        if let Some(t) = sdr.as_ref().filter(|t| t.size == size) {
            return Ok(t.rtv.clone());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1),
            Height: size.1.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let (mut texture, mut rtv, mut srv) = (None, None, None);
        // SAFETY: a valid descriptor; views of the texture just made, on its device.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.as_ref().context("the SDR target")?;
            device.CreateRenderTargetView(texture, None, Some(&mut rtv))?;
            device.CreateShaderResourceView(texture, None, Some(&mut srv))?;
        }
        let made = SdrTarget { size, rtv: rtv.context("the SDR target's view")?, srv: srv.context("the SDR target's view")? };
        let rtv = made.rtv.clone();
        *sdr = Some(made);
        Ok(rtv)
    }

    /// Writes the display's picture into `output` (scRGB) from the frame in [`HdrOutPass::sdr_target`] and the HDR
    /// lit buffer `scene`. `paper_white` is what SDR white is shown at and `peak` the most the display shows, in nits.
    pub fn run(&self, ctx: &ID3D11DeviceContext, scene: &ID3D11ShaderResourceView, output: &ID3D11RenderTargetView, size: (u32, u32), paper_white: f32, peak: f32) -> Result<()> {
        self.run_under(ctx, scene, output, size, paper_white, peak, 0.0)
    }

    /// [`HdrOutPass::run`] with `cover` (0 to 1) of the SDR picture hidden by something drawn over it that the scene
    /// knows nothing of (the preview's loader): by that much the picture is the SDR one alone, so the scene's
    /// highlights don't shine through what covers them. 0 is `run`.
    #[allow(clippy::too_many_arguments, reason = "run's arguments and the cover")]
    pub fn run_under(&self, ctx: &ID3D11DeviceContext, scene: &ID3D11ShaderResourceView, output: &ID3D11RenderTargetView, size: (u32, u32), paper_white: f32, peak: f32, cover: f32) -> Result<()> {
        let sdr = self.sdr.borrow();
        let sdr = sdr.as_ref().context("the frame was not drawn into the SDR target")?;
        let consts = Consts { paper_white: paper_white.max(1.0), peak: peak.max(paper_white), blend_from: BLEND_FROM, blend_to: BLEND_TO, scene_share: 1.0 - cover.clamp(0.0, 1.0), unused: [0.0; 3] };
        // SAFETY: every object belongs to this device; the constants are read for the call only; the inputs are
        // unbound again so the next frame can draw into them.
        unsafe {
            ctx.UpdateSubresource(&self.consts, 0, None, (&raw const consts).cast(), 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(output.clone())]), None);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(sdr.srv.clone()), Some(scene.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[viewport(size.0, size.1)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }]));
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::gpu::{GpuTexture, TextureData, read_subresource};
    use viewport::{Gpu, GpuOptions};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT};

    /// One half-float as f32 (the values here are ordinary: no subnormals, infinities or NaNs).
    fn half(bits: u16) -> f32 {
        let (sign, exp, man) = (bits >> 15, (bits >> 10) & 31, bits & 1023);
        let v = if exp == 0 { 0.0 } else { (1.0 + f32::from(man) / 1024.0) * 2f32.powi(i32::from(exp) - 15) };
        if sign == 1 { -v } else { v }
    }

    /// What the pass writes for a frame that is `sdr` (display values) everywhere over a scene that is `scene`.
    fn out(gpu: &Gpu, pass: &HdrOutPass, sdr: [f32; 3], scene: [f32; 3], paper: f32, peak: f32) -> [f32; 3] {
        let device = gpu.device();
        let size = (4u32, 4u32);
        let rtv = pass.sdr_target(device, size).unwrap();
        // SAFETY: a live view of this device.
        unsafe { gpu.context().ClearRenderTargetView(&rtv, &[sdr[0], sdr[1], sdr[2], 1.0]) };
        let texel: Vec<u8> = [scene[0], scene[1], scene[2], 1.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        let pixels: Vec<u8> = texel.iter().copied().cycle().take(texel.len() * 16).collect();
        let scene_tex = GpuTexture::from_data(device, &TextureData::single_2d(DXGI_FORMAT_R32G32B32A32_FLOAT, 4, 4, &pixels), None, "scene").unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 4,
            Height: 4,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut target, mut view) = (None, None);
        // SAFETY: a valid descriptor; a view of the texture just made.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut target)).unwrap();
            device.CreateRenderTargetView(target.as_ref().unwrap(), None, Some(&mut view)).unwrap();
        }
        pass.run(gpu.context(), scene_tex.srv().unwrap(), view.as_ref().unwrap(), size, paper, peak).unwrap();
        let read = read_subresource(device, gpu.context(), target.as_ref().unwrap(), 0, 0).unwrap();
        let at = (read.row_pitch as usize) + 8; // row 1, column 1
        let px = |i: usize| half(u16::from_le_bytes([read.data[at + i * 2], read.data[at + i * 2 + 1]]));
        [px(0), px(1), px(2)]
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 0.01 * y.abs().max(0.05))
    }

    #[test]
    fn the_hdr_picture_is_the_sdr_one_until_the_scene_is_brighter_and_stays_under_the_peak() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = HdrOutPass::new(gpu.device()).unwrap();
        let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let (paper, peak) = (200.0, 1000.0);
        let white = paper / 80.0;
        // A mid-tone the scene is no brighter than: the SDR picture, at SDR white.
        let grey = out(&gpu, &pass, [0.5; 3], [0.2; 3], paper, peak);
        assert!(close(grey, [lin(0.5) * white; 3]), "{grey:?}");
        // SDR white where the scene is no brighter either (a white wall under the tonemap's own white): unchanged.
        let wall = out(&gpu, &pass, [1.0; 3], [0.9; 3], paper, peak);
        assert!(close(wall, [white; 3]), "{wall:?}");
        // SDR white where the scene is three times it: the scene's luminance (under the knee at 3.75 of 5).
        let bright = out(&gpu, &pass, [1.0; 3], [3.0; 3], paper, peak);
        assert!(close(bright, [3.0 * white; 3]), "{bright:?}");
        // Far past the display: eased in under its peak (1000 nits = 12.5), never over.
        let sun = out(&gpu, &pass, [1.0; 3], [400.0; 3], paper, peak);
        assert!(sun[0] > 3.75 * white && sun[0] <= peak / 80.0 + 0.01, "{sun:?}");
        // A bleached highlight takes its colour back from the scene: orange light the tonemap drew near white.
        let fire = out(&gpu, &pass, [1.0, 0.95, 0.85], [6.0, 2.0, 0.3], paper, peak);
        assert!(fire[0] > fire[1] * 2.0 && fire[1] > fire[2] * 3.0, "{fire:?}");
        // A display that says nothing useful about its peak (0) is taken as showing SDR white at most.
        let unknown = out(&gpu, &pass, [1.0; 3], [3.0; 3], paper, 0.0);
        assert!(unknown[0] <= white + 0.01, "{unknown:?}");
        // Under a loader that covers the whole picture, the scene's highlights stay out of it: the SDR picture.
        let rtv = pass.sdr_target(gpu.device(), (4, 4)).unwrap();
        // SAFETY: a live view of this device.
        unsafe { gpu.context().ClearRenderTargetView(&rtv, &[1.0, 1.0, 1.0, 1.0]) };
        assert!(close(covered(&gpu, &pass, [3.0; 3], paper, peak, 1.0), [white; 3]));
        assert!(close(covered(&gpu, &pass, [3.0; 3], paper, peak, 0.0), bright), "no cover is the plain pass");
    }

    /// What the pass writes over the SDR target as it stands, with `cover` of it hidden.
    fn covered(gpu: &Gpu, pass: &HdrOutPass, scene: [f32; 3], paper: f32, peak: f32, cover: f32) -> [f32; 3] {
        let device = gpu.device();
        let texel: Vec<u8> = [scene[0], scene[1], scene[2], 1.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        let pixels: Vec<u8> = texel.iter().copied().cycle().take(texel.len() * 16).collect();
        let scene_tex = GpuTexture::from_data(device, &TextureData::single_2d(DXGI_FORMAT_R32G32B32A32_FLOAT, 4, 4, &pixels), None, "scene").unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 4,
            Height: 4,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut target, mut view) = (None, None);
        // SAFETY: a valid descriptor; a view of the texture just made.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut target)).unwrap();
            device.CreateRenderTargetView(target.as_ref().unwrap(), None, Some(&mut view)).unwrap();
        }
        pass.run_under(gpu.context(), scene_tex.srv().unwrap(), view.as_ref().unwrap(), (4, 4), paper, peak, cover).unwrap();
        let read = read_subresource(device, gpu.context(), target.as_ref().unwrap(), 0, 0).unwrap();
        let at = (read.row_pitch as usize) + 8;
        let px = |i: usize| half(u16::from_le_bytes([read.data[at + i * 2], read.data[at + i * 2 + 1]]));
        [px(0), px(1), px(2)]
    }
}
