//! The preview loader's picture (not APE's: 0.4.4 said "Loading…"): the empty viewport's background while a load
//! has nothing to draw yet, drawn over the finished 8-bit frame when a [`LoaderFrame`] says so and not otherwise, so a
//! frame without a loader is the frame it always was. It is never drawn over a model: a reload leaves the render alone.
//!
//! One pixel shader (`ps`), blended over the frame with premultiplied alpha (the frame's own alpha is kept): a deep
//! vignette of the theme's viewport colour; a soft diagonal mist in the lighting state's and the theme's colours; a
//! quiet plane of round dots, lifted a little in the mist; and a sparse constellation of softly glowing nodes joined by
//! hairlines, drifting at their own depths. Dithered, so the 8-bit target doesn't band.
//!
//! The constellation is worked out on the CPU each frame (`preview::loader::constellation`, a few dozen points) and
//! handed to the shader, so the pane's 2D stand-in draws the same one; the mist and the dots are the same formulas as
//! `preview::loader::backdrop` and `dot_alpha`, which the tests hold the shader to.

use std::sync::OnceLock;

use anyhow::{Context as _, Result, anyhow};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

use super::quad::viewport;
use crate::preview::loader::{self, LoaderFrame, LoaderLook, MAX_EDGES, MAX_NODES};
use crate::shaders::compile_inline;

/// The loader's shaders: `vs`, `ps`.
pub const SOURCE: &str = "
cbuffer Loader : register(b0) {
    float2 size;        // physical pixels
    float scale;        // physical pixels per logical pixel
    float time;         // seconds
    float intensity;    // 0..1
    float lightTheme;   // 1 for a light theme
    float pitch;        // the dot plane's pitch, logical pixels
    float dotRadius;    // logical pixels
    uint nodeCount;
    uint edgeCount;
    float hairline;     // a line's full width, logical pixels
    float unused;
    float4 background;
    float4 backgroundLift;
    float4 accent;
    float4 accentLift;
    float4 dotColor;
    float4 lightA;
    float4 lightB;
    float4 nodes[30];      // x, y (logical pixels), core radius, glow
    float4 edges[96];      // from x, y, to x, y
    float4 edgeAlpha[24];  // four edges' each
    float4 edgePulse[24];  // four edges' each: 0..1 along a->b, or < 0 when idle
};

struct P { float4 pos : SV_Position; };

P vs(uint id : SV_VertexID) {
    P p;
    float2 uv = float2((id << 1) & 2, id & 2);
    p.pos = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float sq(float x) { return x * x; }

float smooth01(float e0, float e1, float x) {
    float t = saturate((x - e0) / (e1 - e0));
    return t * t * (3.0 - 2.0 * t);
}

float pixelNoise(float2 p) {
    return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
}

float3 screenOver(float3 base, float3 light) { return 1.0 - (1.0 - base) * (1.0 - saturate(light)); }

// preview::loader::backdrop: the vignette and the mist at a point, and how much mist is there.
float3 backdrop(float2 at, float2 extent, float3 tintA, float3 tintB, out float mist) {
    float w = max(extent.x, 1.0);
    float h = max(extent.y, 1.0);
    float2 n = at / float2(w, h);
    float centre = smooth01(0.0, 1.0, 1.0 - length(float2((n.x - 0.5) * 1.2, (n.y - 0.47) * 1.35)));
    float3 corner = background.rgb * (lightTheme > 0.5 ? 0.97 : 0.78);
    float3 base = lerp(corner, backgroundLift.rgb, centre);
    float t = time;
    float2 q = float2((at.x - w * 0.5) / h, (at.y - h * 0.5) / h);
    float2 o = float2(0.05 * sin(t * 0.11), 0.04 * cos(t * 0.083));
    float2 d = float2(0.85, -0.527);
    float along = (q.x - o.x) * d.x + (q.y - o.y) * d.y;
    float across = (q.x - o.x) * -d.y + (q.y - o.y) * d.x;
    float band = exp(-sq(across / 0.25));
    float stir = 0.68 + 0.32 * sin(along * 2.6 + t * 0.17) * cos(across * 4.2 - t * 0.13);
    float2 b = float2(-0.18 + 0.06 * sin(t * 0.07), 0.06 + 0.04 * cos(t * 0.09));
    float bloom = exp(-(sq(q.x - b.x) + sq(q.y - b.y)) / 0.07);
    float breath = 0.92 + 0.08 * sin(t * 0.23);
    mist = (band * stir * 0.8 + bloom * 0.35) * breath;
    float3 tint = lerp(tintA, tintB, smooth01(-0.55, 0.65, along + 0.08 * sin(t * 0.06)));
    float amount = mist * 0.13;
    // Light is added on a dark theme (a screen) and taken away on a light one (a multiply towards the tint).
    return lightTheme > 0.5 ? base * (1.0 - amount * 1.6 * (1.0 - tint)) : 1.0 - (1.0 - base) * (1.0 - tint * amount);
}

float4 ps(P p) : SV_Target {
    float2 pix = p.pos.xy;
    float2 logical = pix / scale;
    float2 extent = size / scale;
    float2 n = logical / extent;
    float3 tintA = lerp(accent.rgb, lightA.rgb, 0.4);
    float3 tintB = lerp(accentLift.rgb, lightB.rgb, 0.5);
    bool light = lightTheme > 0.5;

    float mist;
    float3 col = backdrop(logical, extent, tintA, tintB, mist);

    // The dot plane: round dots on a wide pitch, faint, fainter towards the frame and lifted in the mist.
    float2 cell = floor(logical / pitch);
    float2 centre = (cell + 0.5) * pitch + 0.5;
    float dotCover = saturate((dotRadius - length(logical - centre)) * scale + 0.5);
    float2 cn = centre / extent;
    float fade = 1.0 - smooth01(0.2, 0.78, length(float2((cn.x - 0.5) * 1.1, cn.y - 0.5))) * 0.75;
    col = lerp(col, dotColor.rgb, dotCover * (0.07 + mist * 0.12) * fade);

    // The constellation, faded towards the frame.
    float network = 1.0 - smooth01(0.3, 0.8, length(float2(n.x - 0.5, (n.y - 0.5) * 1.1))) * 0.6;
    float3 ink = light ? lerp(accent.rgb, dotColor.rgb, 0.35) * 0.9 : lerp(dotColor.rgb, tintB, 0.5);
    float3 glowTint = lerp(tintA, tintB, 0.5);
    float strand = 0.0;
    float pulseLine = 0.0;
    float pulseGlow = 0.0;
    for (uint e = 0; e < edgeCount; e++) {
        float4 ab = edges[e];
        float pt = edgePulse[e >> 2][e & 3];
        float pad = pt >= 0.0 ? 8.0 : 2.0;
        float2 lo = min(ab.xy, ab.zw) - pad;
        float2 hi = max(ab.xy, ab.zw) + pad;
        if (any(logical < lo) || any(logical > hi)) continue;
        float2 along = ab.zw - ab.xy;
        float len2 = max(dot(along, along), 1e-4);
        float2 pa = logical - ab.xy;
        float k = saturate(dot(pa, along) / len2);
        float dist = length(pa - along * k);
        float cover = saturate((hairline * 0.5 - dist) * scale + 0.5);
        float ea = edgeAlpha[e >> 2][e & 3];
        strand = max(strand, cover * ea);
        if (pt >= 0.0) {
            float env = sin(pt * 3.14159265);
            float segLen = sqrt(len2);
            float alongD = abs(k - pt) * segLen;
            float trail = exp(-sq(alongD / 18.0)) * env * ea;
            pulseLine = max(pulseLine, cover * trail);
            float2 pp = ab.xy + along * pt;
            float pd2 = dot(logical - pp, logical - pp);
            pulseGlow += exp(-pd2 / 30.0) * env * ea;
        }
    }
    col = lerp(col, ink, strand * 0.22 * network);
    col = light
        ? lerp(col, ink, saturate(pulseLine * 0.42 + pulseGlow * 0.14) * network)
        : screenOver(col, glowTint * saturate(pulseLine * 0.55 + pulseGlow * 0.24) * network);
    float core = 0.0;
    float halo = 0.0;
    float ring = 0.0;
    for (uint i = 0; i < nodeCount; i++) {
        float4 nd = nodes[i];
        float2 dv = logical - nd.xy;
        float d2 = dot(dv, dv);
        float reach = nd.z * 5.0;
        if (d2 > reach * reach * 9.0) continue;
        float dist = sqrt(d2);
        core = max(core, saturate((nd.z - dist) * scale + 0.5) * nd.w);
        halo += exp(-d2 / (reach * reach)) * nd.w;
        if (nd.z > 2.05) {
            float ringR = nd.z * 3.1;
            float ringCover = saturate((hairline * 0.5 - abs(dist - ringR)) * scale + 0.5);
            ring = max(ring, ringCover * nd.w);
        }
    }
    col = lerp(col, ink, (core * 0.78 + ring * 0.14) * network);
    col = light ? lerp(col, ink, saturate(halo) * 0.13 * network) : screenOver(col, glowTint * saturate(halo) * 0.32 * network);

    // A grain of dither, so the mist's gradients don't band in 8 bits.
    col += (pixelNoise(pix + frac(time) * 61.0) - 0.5) * (1.5 / 255.0);
    col = saturate(col);
    return float4(col * intensity, intensity);
}";

/// The pass's constant buffer (`Loader` in [`SOURCE`]).
#[repr(C)]
#[derive(Clone, Copy)]
struct Consts {
    size: [f32; 2],
    scale: f32,
    time: f32,
    intensity: f32,
    light_theme: f32,
    pitch: f32,
    dot_radius: f32,
    node_count: u32,
    edge_count: u32,
    hairline: f32,
    unused: f32,
    background: [f32; 4],
    background_lift: [f32; 4],
    accent: [f32; 4],
    accent_lift: [f32; 4],
    dot: [f32; 4],
    light_a: [f32; 4],
    light_b: [f32; 4],
    nodes: [[f32; 4]; MAX_NODES],
    edges: [[f32; 4]; MAX_EDGES],
    edge_alpha: [[f32; 4]; MAX_EDGES / 4],
    edge_pulse: [[f32; 4]; MAX_EDGES / 4],
}

/// What one loader frame is drawn from.
pub struct LoaderInputs {
    pub frame: LoaderFrame,
    pub look: LoaderLook,
    /// The lighting state's two colours (`preview::loader::light_tints`).
    pub tints: ([f32; 3], [f32; 3]),
    /// The loader clock's time.
    pub time: std::time::Duration,
    /// Physical pixels, and physical pixels per logical pixel.
    pub size: (u32, u32),
    pub scale: f32,
}

pub struct LoaderPass {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    consts: ID3D11Buffer,
    blend: ID3D11BlendState,
    depth: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
}

fn rgb1(c: [f32; 3]) -> [f32; 4] {
    [c[0], c[1], c[2], 1.0]
}

/// The compiled shaders (`vs`, `ps`). Compiling them takes a while, so it is done once for the process, and off the
/// render thread when [`warm`] was called in time.
fn bytecode() -> Result<&'static [Vec<u8>; 2]> {
    static CODE: OnceLock<std::result::Result<[Vec<u8>; 2], String>> = OnceLock::new();
    CODE.get_or_init(|| {
        let compile = |entry: &str, profile: &str| compile_inline(SOURCE, entry, profile).map_err(|e| format!("the loader's {entry}: {e:#}"));
        Ok([compile("vs", "vs_5_0")?, compile("ps", "ps_5_0")?])
    })
    .as_ref()
    .map_err(|e| anyhow!(e.clone()))
}

/// Compiles the loader's shaders on a worker, so the first loader a viewport draws doesn't wait for them (and a
/// device's start doesn't either: the pass itself is made when a loader is first drawn).
pub fn warm() {
    rayon::spawn(|| {
        let _ = bytecode();
    });
}

/// The shader's constants for one frame.
fn consts(i: &LoaderInputs) -> Consts {
    let (w, h) = (i.size.0.max(1), i.size.1.max(1));
    let scale = if i.scale.is_finite() && i.scale > 0.0 { i.scale } else { 1.0 };
    // The loader only needs the phase: an hour of it keeps a float's precision.
    let time = (i.time.as_secs_f64() % 3600.0) as f32;
    let extent = (w as f32 / scale, h as f32 / scale);
    let (nodes, edges) = loader::constellation(extent, time);
    let mut c = Consts {
        size: [w as f32, h as f32],
        scale,
        time,
        intensity: i.frame.intensity.clamp(0.0, 1.0),
        light_theme: f32::from(u8::from(i.look.light)),
        pitch: loader::dot_pitch(extent.0),
        dot_radius: loader::DOT_RADIUS,
        node_count: nodes.len().min(MAX_NODES) as u32,
        edge_count: edges.len().min(MAX_EDGES) as u32,
        hairline: loader::hairline(scale),
        unused: 0.0,
        background: rgb1(i.look.background),
        background_lift: rgb1(i.look.background_lift),
        accent: rgb1(i.look.accent),
        accent_lift: rgb1(i.look.accent_lift),
        dot: rgb1(i.look.dot),
        light_a: rgb1(i.tints.0),
        light_b: rgb1(i.tints.1),
        nodes: [[0.0; 4]; MAX_NODES],
        edges: [[0.0; 4]; MAX_EDGES],
        edge_alpha: [[0.0; 4]; MAX_EDGES / 4],
        edge_pulse: [[-1.0; 4]; MAX_EDGES / 4],
    };
    for (slot, n) in c.nodes.iter_mut().zip(&nodes) {
        *slot = [n.x, n.y, n.radius, n.glow];
    }
    for (k, e) in edges.iter().take(MAX_EDGES).enumerate() {
        c.edges[k] = [e.a.0, e.a.1, e.b.0, e.b.1];
        c.edge_alpha[k / 4][k % 4] = e.alpha;
        c.edge_pulse[k / 4][k % 4] = e.pulse;
    }
    c
}

impl LoaderPass {
    pub fn new(device: &ID3D11Device) -> Result<LoaderPass> {
        let [vs_code, ps_code] = bytecode()?;
        let consts_desc = D3D11_BUFFER_DESC { ByteWidth: size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        // Premultiplied over the frame; the frame's alpha (its coverage, for a composited viewport) is left alone.
        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ZERO,
            DestBlendAlpha: D3D11_BLEND_ONE,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO, DepthFunc: D3D11_COMPARISON_ALWAYS, ..Default::default() };
        let raster_desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
        let (mut vs, mut ps, mut consts, mut blend, mut depth, mut raster) = (None, None, None, None, None, None);
        // SAFETY: valid bytecode and descriptors; the out-parameters are valid.
        unsafe {
            device.CreateVertexShader(vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(ps_code, None, Some(&mut ps))?;
            device.CreateBuffer(&consts_desc, None, Some(&mut consts))?;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(LoaderPass {
            vs: vs.context("vs")?,
            ps: ps.context("ps")?,
            consts: consts.context("constants")?,
            blend: blend.context("blend")?,
            depth: depth.context("depth")?,
            raster: raster.context("raster")?,
        })
    }

    /// Draws the loader over `output` (the finished 8-bit frame). Nothing is drawn for a frame that isn't shown.
    pub fn run(&self, ctx: &ID3D11DeviceContext, output: &ID3D11RenderTargetView, i: &LoaderInputs) -> Result<()> {
        if !i.frame.shown {
            return Ok(());
        }
        let consts = consts(i);
        let (w, h) = (consts.size[0] as u32, consts.size[1] as u32);
        // SAFETY: every object belongs to this device; the constants are read for the call only.
        unsafe {
            ctx.UpdateSubresource(&self.consts, 0, None, (&raw const consts).cast(), 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(output.clone())]), None);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.HSSetShader(None, None);
            ctx.DSSetShader(None, None);
            ctx.GSSetShader(None, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[viewport(w, h)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }]));
            ctx.OMSetBlendState(&self.blend, Some(&[1.0; 4]), u32::MAX);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.Draw(3, 0);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::time::Duration;

    use super::*;
    use crate::environment::Light;
    use crate::gpu::{GpuTexture, TargetDesc, read_subresource};
    use crate::preview::loader::{backdrop, dot_centre, light_tints};
    use viewport::{Gpu, GpuOptions};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    #[test]
    fn the_loaders_shaders_compile_and_its_constants_fit() {
        for (entry, profile) in [("vs", "vs_5_0"), ("ps", "ps_5_0")] {
            let code = compile_inline(SOURCE, entry, profile);
            assert!(code.as_ref().is_ok_and(|c| !c.is_empty()), "{entry}: {}", code.err().map(|e| format!("{e:#}")).unwrap_or_default());
        }
        assert_eq!(size_of::<Consts>() % 16, 0);
        assert!(
            SOURCE.contains(&format!("nodes[{MAX_NODES}]"))
                && SOURCE.contains(&format!("edges[{MAX_EDGES}]"))
                && SOURCE.contains(&format!("edgeAlpha[{}]", MAX_EDGES / 4))
                && SOURCE.contains(&format!("edgePulse[{}]", MAX_EDGES / 4))
        );
    }

    struct Rig {
        gpu: Gpu,
        pass: LoaderPass,
        target: GpuTexture,
        size: (u32, u32),
    }

    fn rig(w: u32, h: u32) -> Rig {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = LoaderPass::new(gpu.device()).unwrap();
        let mut desc = TargetDesc::new(DXGI_FORMAT_R8G8B8A8_UNORM, w, h);
        desc.rtv = DXGI_FORMAT_R8G8B8A8_UNORM;
        desc.srv = DXGI_FORMAT_R8G8B8A8_UNORM;
        let target = GpuTexture::target(gpu.device(), &desc, "frame").unwrap();
        Rig { gpu, pass, target, size: (w, h) }
    }

    fn light_look() -> LoaderLook {
        let c = |r: u8, g: u8, b: u8| [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0];
        LoaderLook { background: c(232, 235, 240), background_lift: c(246, 247, 249), accent: c(44, 104, 222), accent_lift: c(86, 140, 240), dot: c(120, 128, 142), light: true }
    }

    impl Rig {
        /// The frame (cleared to mid grey, alpha 0.25) after the loader drew `frame` over it.
        fn draw(&self, frame: LoaderFrame, look: LoaderLook, time_ms: u64) -> Vec<[u8; 4]> {
            // SAFETY: a live view of this device.
            unsafe { self.gpu.context().ClearRenderTargetView(self.target.rtv().unwrap(), &[0.5, 0.5, 0.5, 0.25]) };
            let inputs = LoaderInputs { frame, look, tints: light_tints(&Light::default()), time: Duration::from_millis(time_ms), size: self.size, scale: 1.0 };
            self.pass.run(self.gpu.context(), self.target.rtv().unwrap(), &inputs).unwrap();
            let texture: ID3D11Texture2D = windows::core::Interface::cast(&self.target.resource).unwrap();
            let read = read_subresource(self.gpu.device(), self.gpu.context(), &texture, 0, 0).unwrap();
            let (w, h) = (self.size.0 as usize, self.size.1 as usize);
            (0..w * h)
                .map(|i| {
                    let at = (i / w) * read.row_pitch as usize + (i % w) * 4;
                    [read.data[at], read.data[at + 1], read.data[at + 2], read.data[at + 3]]
                })
                .collect()
        }
    }

    fn untouched(px: &[[u8; 4]]) -> bool {
        px.iter().all(|p| *p == [128, 128, 128, 64])
    }

    const FULL: LoaderFrame = LoaderFrame { shown: true, intensity: 1.0, animating: true };

    #[test]
    fn no_loader_leaves_the_frame_alone_and_a_loader_keeps_its_alpha() {
        let rig = rig(64, 64);
        let look = LoaderLook::default();
        assert!(untouched(&rig.draw(LoaderFrame::OFF, look, 500)), "off: not a pixel");
        // Not there yet (the first frame of the ease), or faded away: the frame's own pixels.
        assert!(untouched(&rig.draw(LoaderFrame { intensity: 0.0, ..FULL }, look, 500)));
        // Fully in, it is the whole picture: the theme's dark viewport, not the grey frame.
        let full = rig.draw(FULL, look, 500);
        assert!(full.iter().all(|p| p[3] == 64), "the frame's alpha is kept");
        let dark = full.iter().filter(|p| p[0] < 60 && p[1] < 60 && p[2] < 80).count();
        assert!(dark * 10 > full.len() * 9, "dark nearly all over: {dark} of {}", full.len());
        // Half faded, it is half the frame.
        let half = rig.draw(LoaderFrame { intensity: 0.5, ..FULL }, look, 500);
        let between = |a: &[u8; 4], b: &[u8; 4]| (0..3).all(|c| (f32::from(a[c]) - (f32::from(b[c]) * 0.5 + 64.0)).abs() <= 1.5);
        assert!(half.iter().zip(&full).all(|(h, f)| between(h, f) && h[3] == 64), "half the loader over half the frame");
    }

    /// A 400×260 view of the loader (a small pane's size), for the tests that look at it as a picture.
    fn picture(rig: &Rig, look: LoaderLook, time_ms: u64) -> Vec<[u8; 4]> {
        rig.draw(FULL, look, time_ms)
    }

    fn luma(p: [u8; 4]) -> f32 {
        f32::from(p[0]) * 0.2126 + f32::from(p[1]) * 0.7152 + f32::from(p[2]) * 0.0722
    }

    #[test]
    fn the_cold_loader_is_a_quiet_dark_field_with_dots_mist_and_a_network_and_it_moves() {
        let rig = rig(400, 260);
        let (w, h) = (400usize, 260usize);
        let px = picture(&rig, LoaderLook::default(), 4000);
        let lumas: Vec<f32> = px.iter().map(|p| luma(*p)).collect();
        let mean = lumas.iter().sum::<f32>() / lumas.len() as f32;
        let corner = luma(px[0]);
        let middle = luma(px[(h / 2) * w + w / 2 + 3]);
        assert!(mean < 45.0, "a dark field: {mean}");
        assert!(corner < middle, "a vignette: {corner} against {middle}");
        // The dots: the plane's dot centres are a little lighter than the pixel between them.
        let pitch = loader::dot_pitch(w as f32);
        let mut lifted = 0;
        let mut dots = 0;
        for row in 2..10u32 {
            for column in 2..18u32 {
                let (cx, cy) = dot_centre(column, row, pitch);
                let (x, y) = (cx as usize, cy as usize);
                if x + 8 >= w || y >= h {
                    continue;
                }
                dots += 1;
                lifted += usize::from(luma(px[y * w + x]) > luma(px[y * w + x + 8]) + 2.0);
            }
        }
        assert!(lifted * 4 > dots * 3, "{lifted} of {dots} dots show");
        // No pixel glares: the brightest is a node's core, still well short of white.
        let brightest = lumas.iter().copied().fold(0.0, f32::max);
        assert!(brightest > mean + 25.0 && brightest < 200.0, "the nodes glow softly: {brightest}");
        // It drifts: a second later the picture is a little different, and only a little.
        let later = picture(&rig, LoaderLook::default(), 5000);
        let changed = px.iter().zip(&later).filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 3)).count();
        assert!(changed > 0, "it moves");
        assert!(changed * 5 < px.len(), "slowly: {changed} of {} pixels changed visibly in a second", px.len());
    }

    #[test]
    fn a_light_theme_keeps_the_field_light_and_the_network_darker() {
        let rig = rig(400, 260);
        let px = picture(&rig, light_look(), 4000);
        let lumas: Vec<f32> = px.iter().map(|p| luma(*p)).collect();
        let mean = lumas.iter().sum::<f32>() / lumas.len() as f32;
        let darkest = lumas.iter().copied().fold(255.0, f32::min);
        assert!(mean > 200.0, "a light field: {mean}");
        assert!(darkest < mean - 25.0 && darkest > 60.0, "the nodes are ink, not holes: {darkest}");
    }

    #[test]
    fn the_shader_draws_the_same_backdrop_as_the_rust() {
        let rig = rig(400, 260);
        let (w, h) = (400u32, 260u32);
        let tints = light_tints(&Light::default());
        let (nodes, edges) = loader::constellation((w as f32, h as f32), 4.0);
        for look in [LoaderLook::default(), light_look()] {
            let px = picture(&rig, look, 4000);
            let mut checked = 0;
            for y in (5..h).step_by(13) {
                for x in (3..w).step_by(11) {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    // Away from the dots and the network, the picture is the backdrop alone.
                    let pitch = loader::dot_pitch(w as f32);
                    let (dx, dy) = ((fx - 0.5).rem_euclid(pitch) - pitch * 0.5, (fy - 0.5).rem_euclid(pitch) - pitch * 0.5);
                    let near_dot = dx.hypot(dy) < 2.5;
                    let near_node = nodes.iter().any(|n| (n.x - fx).hypot(n.y - fy) < n.radius * 16.0);
                    let near_edge = edges.iter().any(|e| {
                        let (ax, ay, bx, by) = (e.a.0, e.a.1, e.b.0, e.b.1);
                        let (vx, vy) = (bx - ax, by - ay);
                        let k = (((fx - ax) * vx + (fy - ay) * vy) / (vx * vx + vy * vy).max(1e-4)).clamp(0.0, 1.0);
                        (fx - ax - vx * k).hypot(fy - ay - vy * k) < if e.pulse >= 0.0 { 10.0 } else { 3.0 }
                    });
                    if near_dot || near_node || near_edge {
                        continue;
                    }
                    let (want, _) = backdrop((fx, fy), (w as f32, h as f32), 4.0, &look, tints);
                    let got = px[(y * w + x) as usize];
                    for c in 0..3 {
                        let diff = (f32::from(got[c]) - want[c] * 255.0).abs();
                        assert!(diff <= 2.5, "({x}, {y}) channel {c}: the shader {} against {}", got[c], want[c] * 255.0);
                    }
                    checked += 1;
                }
            }
            assert!(checked > 200, "{checked} points compared");
        }
    }

    /// Writes the loader at 960×600, dark and light, to `APEX_LOADER_PNG_DIR` when it is set (for a look by eye).
    #[test]
    fn writes_a_picture_of_the_loader_when_asked() {
        let Some(dir) = std::env::var_os("APEX_LOADER_PNG_DIR") else { return };
        let rig = rig(960, 600);
        for (name, look) in [("loader-dark.png", LoaderLook::default()), ("loader-light.png", light_look())] {
            let px = picture(&rig, look, 4000);
            let rgba: Vec<u8> = px.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            viewport::Image { width: 960, height: 600, rgba }.save_png(&std::path::Path::new(&dir).join(name)).unwrap();
        }
    }
}
