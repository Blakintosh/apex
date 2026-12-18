//! The skybox blur (not APE's: a preview option). It runs straight after the sky stage has drawn into the HDR lit
//! buffer RT33 and before any of the model is drawn there, so what it blurs is the sky alone, in linear HDR, and the
//! model is drawn sharp over it afterwards. With no blur asked for the pass isn't run at all.
//!
//! The sky stage only draws where no geometry is (the prepass and the G-buffer have filled DS0 by then), so under the
//! model RT33 still holds the clear colour. A plain blur would smear that colour out from behind the model's outline
//! as a halo. So the blur is of the sky's own pixels only: every level carries (colour × is-sky, is-sky), the levels
//! are blurred as they are, and the result is colour ÷ coverage, which near the model is the average of the sky pixels
//! in reach and nothing else. It is written back over the sky's pixels only (DS0 = 0: reversed Z, nothing nearer).
//!
//! The blur itself is a dual-filter pyramid: each level halves the one above with five bilinear taps, then each is
//! widened back up with eight. How deep the pyramid goes sets the radius; a fraction of a level is the deepest level
//! blended in by that fraction, so the radius follows the amount without steps.

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

use super::quad::viewport;
use crate::gpu::GpuTexture;
use crate::shaders::compile_inline;
use crate::targets::{SKY_BLUR_LEVELS, TargetSet, id};

/// The blur's shaders: `vs`, `psMask`, `psDown`, `psUp`, `psComposite`.
pub const SOURCE: &str = "
Texture2D source : register(t0);
Texture2D<float> depthTex : register(t1);
SamplerState linearClamp : register(s0);

cbuffer SkyBlur : register(b0) {
    float2 texel;   // one texel of `source`, in uv
    float weight;   // how much of the blurred sky the composite shows
    float unused;
};

struct P { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

P vs(uint id : SV_VertexID) {
    P p;
    p.uv = float2((id << 1) & 2, id & 2);
    p.pos = float4(p.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float4 tap(float2 uv) { return source.SampleLevel(linearClamp, uv, 0); }

// The lit buffer's sky pixels (nothing drawn at them: depth 0), premultiplied by being one.
float4 psMask(P p) : SV_Target {
    int3 at = int3(p.pos.xy, 0);
    float sky = depthTex.Load(at) <= 0.0 ? 1.0 : 0.0;
    return float4(source.Load(at).rgb * sky, sky);
}

// Half size: the centre and the four corners a source texel out.
float4 psDown(P p) : SV_Target {
    float4 s = tap(p.uv) * 4.0;
    s += tap(p.uv + float2(-texel.x, -texel.y));
    s += tap(p.uv + float2(texel.x, -texel.y));
    s += tap(p.uv + float2(-texel.x, texel.y));
    s += tap(p.uv + float2(texel.x, texel.y));
    return s / 8.0;
}

// Double size: a tent of eight taps around the pixel.
float4 widened(float2 uv) {
    float2 h = texel * 0.5;
    float4 s = tap(uv + float2(-h.x * 2.0, 0.0));
    s += tap(uv + float2(-h.x, h.y)) * 2.0;
    s += tap(uv + float2(0.0, h.y * 2.0));
    s += tap(uv + float2(h.x, h.y)) * 2.0;
    s += tap(uv + float2(h.x * 2.0, 0.0));
    s += tap(uv + float2(h.x, -h.y)) * 2.0;
    s += tap(uv + float2(0.0, -h.y * 2.0));
    s += tap(uv + float2(-h.x, -h.y)) * 2.0;
    return s / 12.0;
}

float4 psUp(P p) : SV_Target { return widened(p.uv); }

// Back over the lit buffer: the blurred sky where the sky is, by `weight`; a pixel with no sky in reach keeps its own.
float4 psComposite(P p) : SV_Target {
    if (depthTex.Load(int3(p.pos.xy, 0)) > 0.0) discard;
    float4 s = widened(p.uv);
    return float4(s.rgb / max(s.a, 1e-4), weight * smoothstep(0.0, 0.02, s.a));
}";

/// The pass's constant buffer (`SkyBlur` in [`SOURCE`]).
#[repr(C)]
#[derive(Clone, Copy)]
struct Consts {
    texel: [f32; 2],
    weight: f32,
    unused: f32,
}

/// How deep the pyramid goes for a blur amount in a `width`×`height` viewport: 0 is no blur, and each whole level
/// doubles the radius. The radius grows with the amount to the power 1.6 up to 9% of the viewport's height, so a
/// quarter is a hint of bokeh (about 1% of the height), a half a soft studio backdrop (3%), three quarters creamy (6%)
/// and the whole a smooth ambient wash (9%); the same amount looks the same in a small pane and a large window.
pub fn depth_for(amount: f32, width: u32, height: u32) -> f32 {
    if amount.is_nan() || amount <= 0.0 {
        return 0.0;
    }
    let radius = 0.09 * height.max(1) as f32 * amount.min(1.0).powf(1.6);
    // The deepest level is still a few texels across.
    let most = ((width.min(height).max(4) as f32).log2().floor() - 1.0).clamp(1.0, (SKY_BLUR_LEVELS - 1) as f32);
    (1.0 + radius).log2().min(most)
}

/// The levels a depth uses and how much the deepest of them counts: `depth` 2.3 is three levels, the third at 0.3.
pub fn levels_for(depth: f32) -> (usize, f32) {
    let levels = (depth.ceil() as usize).clamp(1, SKY_BLUR_LEVELS - 1);
    (levels, (depth - (levels - 1) as f32).clamp(0.0, 1.0))
}

pub struct SkyBlurPass {
    vs: ID3D11VertexShader,
    mask: ID3D11PixelShader,
    down: ID3D11PixelShader,
    up: ID3D11PixelShader,
    composite: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    consts: ID3D11Buffer,
    /// By the blend factor: how much of the deepest level lands on the one above. Only ever over a level that was
    /// just written: a target fresh from the device holds anything, and anything times nought is not nought when it
    /// is not a number.
    blend_factor: ID3D11BlendState,
    /// By the pixel's own alpha (the composite).
    blend_alpha: ID3D11BlendState,
    depth: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
}

fn blend_state(device: &ID3D11Device, src: D3D11_BLEND, dest: D3D11_BLEND) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: src,
        DestBlend: dest,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: src,
        DestBlendAlpha: dest,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut state = None;
    // SAFETY: a valid descriptor and out-parameter.
    unsafe { device.CreateBlendState(&desc, Some(&mut state))? };
    state.context("blend state")
}

impl SkyBlurPass {
    pub fn new(device: &ID3D11Device) -> Result<SkyBlurPass> {
        let vs_code = compile_inline(SOURCE, "vs", "vs_5_0")?;
        let ps = |entry: &str| -> Result<ID3D11PixelShader> {
            let code = compile_inline(SOURCE, entry, "ps_5_0")?;
            let mut shader = None;
            // SAFETY: valid bytecode and out-parameter.
            unsafe { device.CreatePixelShader(&code, None, Some(&mut shader))? };
            shader.with_context(|| format!("sky blur {entry}"))
        };
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let consts_desc = D3D11_BUFFER_DESC { ByteWidth: size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO, DepthFunc: D3D11_COMPARISON_ALWAYS, ..Default::default() };
        let raster_desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
        let (mut vs, mut sampler, mut consts, mut depth, mut raster) = (None, None, None, None, None);
        // SAFETY: valid bytecode and descriptors; the out-parameters are valid.
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
            device.CreateBuffer(&consts_desc, None, Some(&mut consts))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(SkyBlurPass {
            vs: vs.context("vs")?,
            mask: ps("psMask")?,
            down: ps("psDown")?,
            up: ps("psUp")?,
            composite: ps("psComposite")?,
            sampler: sampler.context("sampler")?,
            consts: consts.context("constants")?,
            blend_factor: blend_state(device, D3D11_BLEND_BLEND_FACTOR, D3D11_BLEND_INV_BLEND_FACTOR)?,
            blend_alpha: blend_state(device, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?,
            depth: depth.context("depth")?,
            raster: raster.context("raster")?,
        })
    }

    /// One fullscreen draw of `ps` from `source` (and DS0) into `target`.
    #[allow(clippy::too_many_arguments, reason = "one draw: what it reads, where it writes, and how it lands")]
    fn draw(
        &self,
        ctx: &ID3D11DeviceContext,
        ps: &ID3D11PixelShader,
        source: &GpuTexture,
        depth: &ID3D11ShaderResourceView,
        target: &GpuTexture,
        blend: Option<(&ID3D11BlendState, f32)>,
        weight: f32,
    ) -> Result<()> {
        let consts = Consts { texel: [1.0 / source.width.max(1) as f32, 1.0 / source.height.max(1) as f32], weight, unused: 0.0 };
        let (w, h) = (target.width.max(1), target.height.max(1));
        // SAFETY: every object belongs to this device; the constants are read for the call only; the inputs and the
        // target are unbound again so the next draw can swap them.
        unsafe {
            ctx.UpdateSubresource(&self.consts, 0, None, (&raw const consts).cast(), 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(target.rtv()?.clone())]), None);
            ctx.PSSetShader(ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(source.srv()?.clone()), Some(depth.clone())]));
            ctx.RSSetViewports(Some(&[viewport(w, h)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }]));
            match blend {
                Some((state, factor)) => ctx.OMSetBlendState(state, Some(&[factor; 4]), u32::MAX),
                // No blending: the target's old contents (which may be nothing at all) don't come into it.
                None => ctx.OMSetBlendState(None, None, u32::MAX),
            }
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    /// Blurs the sky in `t`'s HDR lit buffer by `amount` (0 to 1); `depth` is DS0, which says where the sky is.
    /// Returns whether anything was drawn: nothing is for an amount of 0 or less.
    pub fn run(&self, ctx: &ID3D11DeviceContext, t: &TargetSet, depth: &ID3D11ShaderResourceView, amount: f32) -> Result<bool> {
        let depth_of_pyramid = depth_for(amount, t.width, t.height);
        if depth_of_pyramid <= 0.0 {
            return Ok(false);
        }
        let (levels, deepest) = levels_for(depth_of_pyramid);
        let hdr = t.get(id::HDR)?;
        // SAFETY: every object belongs to this device. The tessellation and geometry stages are cleared: a scene
        // pass before this one may have left them set, and every pass after sets its own.
        unsafe {
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.HSSetShader(None, None);
            ctx.DSSetShader(None, None);
            ctx.GSSetShader(None, None);
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.OMSetDepthStencilState(&self.depth, 0);
        }
        self.draw(ctx, &self.mask, hdr, depth, t.sky_blur(0)?, None, 1.0)?;
        for level in 1..=levels {
            self.draw(ctx, &self.down, t.sky_blur(level - 1)?, depth, t.sky_blur(level)?, None, 1.0)?;
        }
        // Back up to half size. The deepest level lands on the one above (written a moment ago) by its fraction; the
        // rest replace.
        for level in (1..levels).rev() {
            let blend = (level + 1 == levels && deepest < 1.0).then_some((&self.blend_factor, deepest));
            self.draw(ctx, &self.up, t.sky_blur(level + 1)?, depth, t.sky_blur(level)?, blend, 1.0)?;
        }
        let weight = if levels == 1 { deepest } else { 1.0 };
        self.draw(ctx, &self.composite, t.sky_blur(1)?, depth, hdr, Some((&self.blend_alpha, 1.0)), weight)?;
        // SAFETY: back to no blending for whoever draws next without setting it.
        unsafe { ctx.OMSetBlendState(None, None, u32::MAX) };
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::gpu::{TextureData, read_subresource};
    use viewport::{Gpu, GpuOptions};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_FLOAT;

    #[test]
    fn the_blurs_shaders_compile() {
        for (entry, profile) in [("vs", "vs_5_0"), ("psMask", "ps_5_0"), ("psDown", "ps_5_0"), ("psUp", "ps_5_0"), ("psComposite", "ps_5_0")] {
            let code = compile_inline(SOURCE, entry, profile);
            assert!(code.as_ref().is_ok_and(|c| !c.is_empty()), "{entry}: {}", code.err().map(|e| format!("{e:#}")).unwrap_or_default());
        }
    }

    #[test]
    fn the_radius_grows_smoothly_with_the_amount_and_with_the_viewport() {
        assert_eq!(depth_for(0.0, 1920, 1080), 0.0);
        assert_eq!(depth_for(-1.0, 1920, 1080), 0.0);
        assert_eq!(depth_for(f32::NAN, 1920, 1080), 0.0);
        // No steps: a hundredth more is a little deeper, never a jump of a level.
        let mut last = 0.0;
        for i in 1..=100 {
            let d = depth_for(i as f32 / 100.0, 1920, 1080);
            assert!(d > last && d - last < 0.9, "{i}%: {last} then {d}");
            last = d;
        }
        // Subtle, medium, heavy, studio at 1080 rows: radii of about 10, 32, 61 and 97 pixels.
        let radius = |a: f32| 2f32.powf(depth_for(a, 1920, 1080)) - 1.0;
        for (amount, px) in [(0.25, 10.6), (0.5, 32.1), (0.75, 61.4), (1.0, 97.2)] {
            assert!((radius(amount) - px).abs() < 0.5, "{amount}: {}", radius(amount));
        }
        assert_eq!(depth_for(5.0, 1920, 1080), depth_for(1.0, 1920, 1080), "over 100% is 100%");
        // A small pane: the same share of its height, and never deeper than its size allows.
        assert!(depth_for(1.0, 400, 225) < depth_for(1.0, 1920, 1080));
        assert_eq!(depth_for(1.0, 16, 100_000), 3.0);
        assert_eq!(depth_for(1.0, 2, 100_000), 1.0);
    }

    #[test]
    fn a_fraction_of_a_level_is_the_deepest_level_blended_in() {
        assert_eq!(levels_for(0.3), (1, 0.3));
        assert_eq!(levels_for(1.0), (1, 1.0));
        let (levels, deepest) = levels_for(2.25);
        assert_eq!(levels, 3);
        assert!((deepest - 0.25).abs() < 1e-6);
        assert_eq!(levels_for(3.0), (3, 1.0));
        assert_eq!(levels_for(99.0), (SKY_BLUR_LEVELS - 1, 1.0));
    }

    /// The HDR lit buffer's pixels (R11G11B10: read through a float copy is not needed, the test's colours are exact
    /// in it) as rgb.
    fn hdr_pixels(gpu: &Gpu, t: &TargetSet) -> Vec<[f32; 3]> {
        let hdr = t.get(id::HDR).unwrap();
        let texture: ID3D11Texture2D = windows::core::Interface::cast(&hdr.resource).unwrap();
        let read = read_subresource(gpu.device(), gpu.context(), &texture, 0, 0).unwrap();
        let unpack = |bits: u32, mantissa: u32| {
            let (m, e) = (bits & ((1 << mantissa) - 1), bits >> mantissa);
            if e == 0 { m as f32 / (1 << mantissa) as f32 * 2f32.powi(-14) } else { (1.0 + m as f32 / (1 << mantissa) as f32) * 2f32.powi(e as i32 - 15) }
        };
        (0..(t.width * t.height) as usize)
            .map(|i| {
                let at = (i / t.width as usize) * read.row_pitch as usize + (i % t.width as usize) * 4;
                let v = u32::from_le_bytes([read.data[at], read.data[at + 1], read.data[at + 2], read.data[at + 3]]);
                [unpack(v & 0x7FF, 6), unpack((v >> 11) & 0x7FF, 6), unpack(v >> 22, 5)]
            })
            .collect()
    }

    const W: u32 = 96;
    const H: u32 = 64;

    /// A sky that is black on its left half and bright (4.0, past SDR white) on its right, with a "model" (depth 0.5)
    /// in a block in the middle whose pixels still hold the frame's clear colour, as the sky stage leaves them. The
    /// depth buffer is a texture of the test's own.
    fn scene(gpu: &Gpu) -> (TargetSet, GpuTexture) {
        let t = TargetSet::new(gpu.device(), W, H);
        let ctx = gpu.context();
        let hdr = t.get(id::HDR).unwrap();
        let rect = |x0: u32, y0: u32, x1: u32, y1: u32| RECT { left: x0 as i32, top: y0 as i32, right: x1 as i32, bottom: y1 as i32 };
        let ctx1: ID3D11DeviceContext1 = windows::core::Interface::cast(ctx).unwrap();
        // SAFETY: a live view of this device; the rectangles are inside the target.
        unsafe {
            ctx.ClearRenderTargetView(hdr.rtv().unwrap(), &[0.0, 0.0, 0.0, 0.0]);
            ctx1.ClearView(hdr.rtv().unwrap(), &[4.0, 4.0, 4.0, 0.0], Some(&[rect(W / 2, 0, W, H)]));
            ctx1.ClearView(hdr.rtv().unwrap(), &crate::passes::frame::CLEAR_COLOR, Some(&[rect(40, 24, 56, 40)]));
        }
        let depths: Vec<u8> = (0..W * H).flat_map(|i| (if model(i % W, i / W) { 0.5f32 } else { 0.0 }).to_le_bytes()).collect();
        let depth = GpuTexture::from_data(gpu.device(), &TextureData::single_2d(DXGI_FORMAT_R32_FLOAT, W, H, &depths), None, "depth").unwrap();
        (t, depth)
    }

    fn model(x: u32, y: u32) -> bool {
        (40..56).contains(&x) && (24..40).contains(&y)
    }

    #[test]
    fn no_blur_draws_nothing_and_a_blur_softens_the_sky_but_never_the_models_pixels() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = SkyBlurPass::new(gpu.device()).unwrap();
        let (t, depth) = scene(&gpu);
        let depth = depth.srv().unwrap();
        let before = hdr_pixels(&gpu, &t);
        assert!(!pass.run(gpu.context(), &t, depth, 0.0).unwrap());
        assert_eq!(hdr_pixels(&gpu, &t), before, "0%: the lit buffer is as the sky stage left it");
        assert!(!(0..SKY_BLUR_LEVELS).any(|l| t.sky_blur_allocated(l)), "and no target was made for it");

        assert!(pass.run(gpu.context(), &t, depth, 0.5).unwrap());
        let after = hdr_pixels(&gpu, &t);
        let at = |px: &[[f32; 3]], x: u32, y: u32| px[(y * W + x) as usize];
        for y in 0..H {
            for x in 0..W {
                if model(x, y) {
                    assert_eq!(at(&after, x, y), at(&before, x, y), "the model's pixel ({x}, {y}) is not the blur's");
                }
            }
        }
        // The hard edge between the dark and the bright sky is a ramp now, and HDR: values past 1 survive.
        let row = 4;
        assert!(at(&after, 4, row)[0] < 0.2 && at(&after, W - 4, row)[0] > 3.8, "far from the edge the sky is itself");
        let (left, right) = (at(&after, W / 2 - 2, row)[0], at(&after, W / 2 + 1, row)[0]);
        assert!(left > 0.1 && right < 3.9 && left < right, "the edge is soft: {left} then {right}");
        assert!((0..W - 1).all(|x| at(&after, x, row)[0] <= at(&after, x + 1, row)[0] + 0.02), "and the ramp only rises");
        // No halo: beside the model the sky is still sky-coloured. Left of it everything in reach is black sky, so the
        // clear colour under the model (0.3, 0.4, 0.5) must not have leaked out.
        let beside = at(&after, 38, 32);
        assert!(beside[0] < 0.25 && beside[2] < 0.25 && (beside[2] - beside[0]).abs() < 0.02, "no blue-grey halo: {beside:?}");
    }

    #[test]
    fn the_blur_does_not_depend_on_what_its_targets_held_before() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = SkyBlurPass::new(gpu.device()).unwrap();
        let (clean, depth) = scene(&gpu);
        pass.run(gpu.context(), &clean, depth.srv().unwrap(), 0.6).unwrap();
        // A device hands out targets holding anything. Here every level starts as not-a-number, which a blend
        // (even by nought) would carry into the picture.
        let (dirty, depth) = scene(&gpu);
        for level in 0..SKY_BLUR_LEVELS {
            // SAFETY: a live view of this device.
            unsafe { gpu.context().ClearRenderTargetView(dirty.sky_blur(level).unwrap().rtv().unwrap(), &[f32::NAN, f32::INFINITY, f32::NAN, f32::NAN]) };
        }
        pass.run(gpu.context(), &dirty, depth.srv().unwrap(), 0.6).unwrap();
        assert_eq!(hdr_pixels(&gpu, &dirty), hdr_pixels(&gpu, &clean));
        // And a second frame over its own leftovers is the same frame.
        pass.run(gpu.context(), &dirty, depth.srv().unwrap(), 0.6).unwrap();
        let again = hdr_pixels(&gpu, &dirty);
        let (twice, depth) = scene(&gpu);
        pass.run(gpu.context(), &twice, depth.srv().unwrap(), 0.6).unwrap();
        pass.run(gpu.context(), &twice, depth.srv().unwrap(), 0.6).unwrap();
        assert_eq!(again, hdr_pixels(&gpu, &twice));
    }

    #[test]
    fn a_deeper_blur_reaches_further() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = SkyBlurPass::new(gpu.device()).unwrap();
        let reach = |amount: f32| {
            let (t, depth) = scene(&gpu);
            pass.run(gpu.context(), &t, depth.srv().unwrap(), amount).unwrap();
            let px = hdr_pixels(&gpu, &t);
            // How far left of the edge the bright half's light gets, on the top row.
            (0..W / 2).filter(|x| px[*x as usize][0] > 0.05).count()
        };
        let (subtle, medium, studio) = (reach(0.25), reach(0.5), reach(1.0));
        assert!(subtle >= 1 && subtle < medium && medium < studio, "{subtle} < {medium} < {studio}");
    }
}
