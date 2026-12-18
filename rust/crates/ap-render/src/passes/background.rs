//! What the preview shows behind the model in place of the skybox (not APE's: a preview option). The sky is still
//! the default; Studio and Solid hide it completely. Only what is behind the model changes: the lighting state, its
//! exposure, probes, sun and shadows, the camera and every shading pass are the sky's frame's, because none of them
//! read the sky stage's pixels.
//!
//! The pass runs where the sky stage would draw (straight after the HDR clear, before any of the model reaches the
//! lit buffer RT33) and writes only the pixels nothing covers (DS0 = 0: reversed Z, nothing nearer), as the sky does.
//! So the model is drawn over it as over the sky, transparents and HDR output included, at any size.
//!
//! - **Solid**: one neutral grey, the shade the user picked.
//! - **Studio**: a grey cyclorama. A floor under the model's lowest point, seen in perspective from the camera, with a
//!   soft contact shadow under the model's footprint and, optionally, a faint grid; it fades into the backdrop towards
//!   the horizon, which darkens upwards. Looking from under the floor shows the backdrop alone.
//!
//! The shades are display greys (sRGB levels); [`scene_from_display`] turns them into the lit buffer's units through
//! the game's tonemap, so a shade looks the same under every lighting state.

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

use super::quad::viewport;
use crate::constants::SceneTransforms;
use crate::scene::matrix::V3;
use crate::shaders::compile_inline;
use crate::targets::{TargetSet, id};

/// What is behind the model.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Background {
    /// The lighting state's skybox (APE's frame).
    #[default]
    Skybox,
    /// A neutral studio: a floor in perspective with a contact shadow, and a faint grid when `grid` is on.
    Studio { grid: bool },
    /// One neutral grey: `shade` is its display level, 0 (black) to [`MAX_SHADE`].
    Solid { shade: f32 },
}

impl Background {
    /// The skybox is drawn (and can be blurred).
    pub fn shows_sky(&self) -> bool {
        matches!(self, Background::Skybox)
    }
}

/// The lightest Solid shade (sRGB level): above it the tonemap's shoulder makes a grey hard to hit.
pub const MAX_SHADE: f32 = 0.7;
/// The Solid shade a fresh install starts on: a mid-dark neutral that sits with the dark themes.
pub const DEFAULT_SHADE: f32 = 0.25;

/// The studio's display levels: the backdrop overhead, at the horizon, and the floor.
const STUDIO_ZENITH: f32 = 0.17;
const STUDIO_HORIZON: f32 = 0.3;
const STUDIO_FLOOR: f32 = 0.33;
/// How dark the contact shadow is at its centre (a share of the floor's light taken away).
const STUDIO_SHADOW: f32 = 0.5;

/// Linear light of an sRGB level.
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The game's tonemap as measured on a frame (see `passes::hdr_out`): scene luminance comes out one to one up to
/// mid-grey (0.18), then 0.45 comes out 0.35 and 0.89 comes out 0.50. (display linear, scene) pairs.
const TONEMAP_POINTS: [(f32, f32); 3] = [(0.18, 0.18), (0.35, 0.45), (0.5, 0.89)];

/// The lit buffer's value that the tonemap shows as the display grey `level` (an sRGB level, clamped to 0 to
/// [`MAX_SHADE`]). Exact below mid-grey; between the measured points above it, interpolated.
pub fn scene_from_display(level: f32) -> f32 {
    let level = if level.is_nan() { 0.0 } else { level.clamp(0.0, MAX_SHADE) };
    let lin = srgb_to_linear(level);
    if lin <= TONEMAP_POINTS[0].0 {
        return lin;
    }
    for pair in TONEMAP_POINTS.windows(2) {
        let ((d0, s0), (d1, s1)) = (pair[0], pair[1]);
        if lin <= d1 {
            return s0 + (s1 - s0) * (lin - d0) / (d1 - d0);
        }
    }
    let ((d0, s0), (d1, s1)) = (TONEMAP_POINTS[1], TONEMAP_POINTS[2]);
    s1 + (s1 - s0) * (lin - d1) / (d1 - d0)
}

/// Where the model stands, for the studio's floor and contact shadow: the floor's height and the footprint's centre
/// and radius, from the model's bounds (bind pose).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Footing {
    pub floor_z: f32,
    pub centre: [f32; 2],
    pub radius: f32,
}

impl Default for Footing {
    /// No model yet: the floor at the origin, a footprint of a couple of feet.
    fn default() -> Self {
        Footing { floor_z: 0.0, centre: [0.0; 2], radius: 24.0 }
    }
}

impl Footing {
    /// Standing on its lowest point, the shadow under its middle as wide as its widest side across the floor.
    pub fn of_bounds(min: V3, max: V3) -> Footing {
        let finite = min.iter().chain(max.iter()).all(|v| v.is_finite()) && (0..3).all(|i| min[i] <= max[i]);
        if !finite {
            return Footing::default();
        }
        let half = [(max[0] - min[0]) * 0.5, (max[1] - min[1]) * 0.5];
        Footing { floor_z: min[2], centre: [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5], radius: half[0].max(half[1]).max(1.0) }
    }
}

/// The grid's cell for a footprint of `radius`: a round 1, 2 or 5 × 10ⁿ units near a quarter of it, so a model is
/// a few cells across at any size.
pub fn grid_cell(radius: f32) -> f32 {
    let want = (radius.max(1.0) * 0.25).max(0.25);
    let decade = 10f32.powf(want.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * decade).min_by(|a, b| (a / want).ln().abs().total_cmp(&(b / want).ln().abs())).unwrap_or(decade)
}

/// The world direction through a point of the view in normalised device coordinates (x right, y up), unnormalised:
/// the near-plane point in camera space, turned into the world.
fn view_ray(t: &SceneTransforms, x: f32, y: f32) -> V3 {
    let row = |v: [f32; 4], m: &[[f32; 4]; 4]| -> [f32; 4] { [0, 1, 2, 3].map(|j| v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j] + v[3] * m[3][j]) };
    let cam = row([x, y, 1.0, 1.0], &t.clp_to_cam);
    let w = if cam[3].abs() > 1e-20 { cam[3] } else { 1.0 };
    let world = row([cam[0] / w, cam[1] / w, cam[2] / w, 0.0], &t.cam_to_wld);
    [world[0], world[1], world[2]]
}

/// The view's rays as the shader rebuilds them: the centre's, and what one unit of x and of y adds.
pub fn ray_basis(t: &SceneTransforms) -> [V3; 3] {
    let centre = view_ray(t, 0.0, 0.0);
    let (right, up) = (view_ray(t, 1.0, 0.0), view_ray(t, 0.0, 1.0));
    [centre, [0, 1, 2].map(|i| right[i] - centre[i]), [0, 1, 2].map(|i| up[i] - centre[i])]
}

/// The pass's shaders: `vs`, `ps`.
pub const SOURCE: &str = "
Texture2D<float> depthTex : register(t0);

cbuffer Background : register(b0) {
    float3 eye;       float studio;
    float3 rayCentre; float floorZ;
    float3 rayRight;  float radius;
    float3 rayUp;     float grid;
    float2 centre;    float2 invSize;
    float3 zenith;    float cell;
    float3 horizon;   float shadow;
    float3 floorTone; float unused;
};

struct P { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

P vs(uint id : SV_VertexID) {
    P p;
    p.uv = float2((id << 1) & 2, id & 2);
    p.pos = float4(p.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float4 ps(P p) : SV_Target {
    float2 ndc = float2(p.pos.x * invSize.x * 2.0 - 1.0, 1.0 - p.pos.y * invSize.y * 2.0);
    float3 dir = normalize(rayCentre + ndc.x * rayRight + ndc.y * rayUp);
    float height = eye.z - floorZ;
    // Where the ray meets the floor (none above the horizon, or from under the floor).
    bool onFloor = studio > 0.5 && height > 0.0 && dir.z < -1e-4;
    float along = onFloor ? height / -dir.z : 0.0;
    float2 hit = eye.xy + dir.xy * along;
    // The grid's derivatives come before any pixel is discarded.
    float2 cells = hit / cell;
    float2 fw = max(fwidth(cells), 1e-5);

    float3 c = horizon;
    if (studio > 0.5) {
        // The backdrop: the horizon's grey, darkening overhead.
        c = lerp(horizon, zenith, sqrt(saturate(dir.z)));
        if (onFloor) {
            float3 f = floorTone;
            float d = length(hit - centre) / max(radius, 1.0);
            f *= 1.0 - shadow * exp(-d * d * 2.5);
            if (grid > 0.5) {
                float2 g = abs(frac(cells - 0.5) - 0.5) / fw;
                float onLine = 1.0 - saturate(min(g.x, g.y));
                // Lines thinner than a pixel apart fade out rather than shimmer.
                float keep = 1.0 - smoothstep(0.08, 0.35, max(fw.x, fw.y));
                f *= 1.0 - 0.16 * onLine * keep;
            }
            // Far away the floor melts into the horizon's grey.
            float far = along / max(radius * 14.0, 1.0);
            c = lerp(f, horizon, saturate(1.0 - exp(-far * far)));
        }
    }
    if (depthTex.Load(int3(p.pos.xy, 0)) > 0.0) discard;
    return float4(c, 1.0);
}";

/// The pass's constant buffer (`Background` in [`SOURCE`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Consts {
    pub eye: V3,
    pub studio: f32,
    pub ray_centre: V3,
    pub floor_z: f32,
    pub ray_right: V3,
    pub radius: f32,
    pub ray_up: V3,
    pub grid: f32,
    pub centre: [f32; 2],
    pub inv_size: [f32; 2],
    pub zenith: V3,
    pub cell: f32,
    pub horizon: V3,
    pub shadow: f32,
    pub floor_tone: V3,
    pub unused: f32,
}

impl Consts {
    /// What the shader needs for `background` seen through `transforms` from `eye` at `size`; `None` for the skybox
    /// (the pass isn't run).
    pub fn new(background: Background, transforms: &SceneTransforms, eye: V3, footing: Footing, size: (u32, u32)) -> Option<Consts> {
        let grey = |level: f32| [scene_from_display(level); 3];
        let [ray_centre, ray_right, ray_up] = ray_basis(transforms);
        let base = Consts {
            eye,
            ray_centre,
            ray_right,
            ray_up,
            floor_z: footing.floor_z,
            radius: footing.radius,
            centre: footing.centre,
            inv_size: [1.0 / size.0.max(1) as f32, 1.0 / size.1.max(1) as f32],
            cell: grid_cell(footing.radius),
            ..Consts::default()
        };
        match background {
            Background::Skybox => None,
            Background::Solid { shade } => Some(Consts { zenith: grey(shade), horizon: grey(shade), floor_tone: grey(shade), ..base }),
            Background::Studio { grid } => Some(Consts {
                studio: 1.0,
                grid: f32::from(u8::from(grid)),
                zenith: grey(STUDIO_ZENITH),
                horizon: grey(STUDIO_HORIZON),
                floor_tone: grey(STUDIO_FLOOR),
                shadow: STUDIO_SHADOW,
                ..base
            }),
        }
    }
}

pub struct BackgroundPass {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    consts: ID3D11Buffer,
    depth: ID3D11DepthStencilState,
    raster: ID3D11RasterizerState,
}

impl BackgroundPass {
    pub fn new(device: &ID3D11Device) -> Result<BackgroundPass> {
        let vs_code = compile_inline(SOURCE, "vs", "vs_5_0")?;
        let ps_code = compile_inline(SOURCE, "ps", "ps_5_0")?;
        let consts_desc = D3D11_BUFFER_DESC { ByteWidth: size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO, DepthFunc: D3D11_COMPARISON_ALWAYS, ..Default::default() };
        let raster_desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ScissorEnable: true.into(), ..Default::default() };
        let (mut vs, mut ps, mut consts, mut depth, mut raster) = (None, None, None, None, None);
        // SAFETY: valid bytecode and descriptors; the out-parameters are valid.
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            device.CreateBuffer(&consts_desc, None, Some(&mut consts))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(BackgroundPass {
            vs: vs.context("background vs")?,
            ps: ps.context("background ps")?,
            consts: consts.context("background constants")?,
            depth: depth.context("depth")?,
            raster: raster.context("raster")?,
        })
    }

    /// Draws the background into `t`'s HDR lit buffer where `depth` (DS0) says nothing is.
    pub fn run(&self, ctx: &ID3D11DeviceContext, t: &TargetSet, depth: &ID3D11ShaderResourceView, consts: &Consts) -> Result<()> {
        let hdr = t.get(id::HDR)?;
        let (w, h) = (t.width.max(1), t.height.max(1));
        let consts = Consts { inv_size: [1.0 / w as f32, 1.0 / h as f32], ..*consts };
        // SAFETY: every object belongs to this device; the constants are read for the call only. The tessellation
        // and geometry stages are cleared (a scene pass before may have left them set), and the inputs and target are
        // unbound again for whoever draws next.
        unsafe {
            ctx.UpdateSubresource(&self.consts, 0, None, (&raw const consts).cast(), 0, 0);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.HSSetShader(None, None);
            ctx.DSSetShader(None, None);
            ctx.GSSetShader(None, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(depth.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[viewport(w, h)]));
            ctx.RSSetScissorRects(Some(&[RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }]));
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.OMSetRenderTargets(Some(&[Some(hdr.rtv()?.clone())]), None);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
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
    use crate::scene::{PreviewCamera, build_view};
    use viewport::{Gpu, GpuOptions};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_FLOAT;

    #[test]
    fn the_backgrounds_shaders_compile() {
        for (entry, profile) in [("vs", "vs_5_0"), ("ps", "ps_5_0")] {
            let code = compile_inline(SOURCE, entry, profile);
            assert!(code.as_ref().is_ok_and(|c| !c.is_empty()), "{entry}: {}", code.err().map(|e| format!("{e:#}")).unwrap_or_default());
        }
    }

    #[test]
    fn the_constants_are_laid_out_as_the_shader_reads_them() {
        assert_eq!(size_of::<Consts>(), 128, "eight float4 registers");
        assert_eq!(std::mem::offset_of!(Consts, centre), 64);
        assert_eq!(std::mem::offset_of!(Consts, floor_tone), 112);
    }

    #[test]
    fn a_display_grey_is_the_scene_value_the_tonemap_shows_as_it() {
        // One to one below mid-grey.
        for level in [0.0, 0.1, 0.25, 0.4] {
            assert!((scene_from_display(level) - srgb_to_linear(level)).abs() < 1e-6, "{level}");
        }
        // Through the measured points above it, and rising all the way.
        let at = |lin: f32| scene_from_display(((lin.powf(1.0 / 2.4)) * 1.055) - 0.055);
        assert!((at(0.35) - 0.45).abs() < 1e-3, "{}", at(0.35));
        // The lightest shade stays below the last measured point (display 0.5, scene 0.89).
        assert!(scene_from_display(MAX_SHADE) > 0.45 && scene_from_display(MAX_SHADE) < 0.89);
        let mut last = -1.0;
        for i in 0..=70 {
            let s = scene_from_display(i as f32 / 100.0);
            assert!(s > last, "{i}%");
            last = s;
        }
        // Clamped: a damaged number is black or the lightest shade, never more.
        assert_eq!(scene_from_display(f32::NAN), 0.0);
        assert_eq!(scene_from_display(-1.0), 0.0);
        assert_eq!(scene_from_display(5.0), scene_from_display(MAX_SHADE));
    }

    #[test]
    fn the_footing_stands_on_the_lowest_point_under_the_middle() {
        let f = Footing::of_bounds([-10.0, -4.0, -2.0], [30.0, 4.0, 50.0]);
        assert_eq!(f, Footing { floor_z: -2.0, centre: [10.0, 0.0], radius: 20.0 });
        assert_eq!(Footing::of_bounds([f32::MAX; 3], [f32::MIN; 3]), Footing::default(), "an empty model's fold");
        assert_eq!(Footing::of_bounds([0.0, 0.0, f32::NAN], [1.0; 3]), Footing::default());
        assert_eq!(Footing::of_bounds([0.0; 3], [0.0; 3]).radius, 1.0, "a point still has a shadow");
    }

    #[test]
    fn the_grid_is_a_round_size_near_a_quarter_of_the_footprint() {
        assert_eq!(grid_cell(40.0), 10.0);
        assert_eq!(grid_cell(8.0), 2.0);
        assert_eq!(grid_cell(20.0), 5.0);
        assert_eq!(grid_cell(400.0), 100.0);
        assert_eq!(grid_cell(0.0), 0.2, "never under a fifth of a unit");
        assert!(grid_cell(f32::NAN).is_finite(), "a damaged radius still gives a grid");
    }

    #[test]
    fn the_rays_are_the_cameras() {
        let camera = PreviewCamera { position: [-100.0, 20.0, 40.0], pitch: 22.5, yaw: 30.0, roll: 0.0, fov: 65.0 };
        let (forward, right, up) = camera.axes();
        let unit = |v: V3| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            v.map(|c| c / l)
        };
        let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        for (w, h) in [(1600, 900), (400, 700)] {
            let view = build_view(&camera, w, h);
            let [centre, dx, dy] = ray_basis(&view.transforms.to_constants());
            assert!(dot(unit(centre), forward) > 0.9999, "{w}x{h}: the centre looks forward");
            // One unit of x reaches the right edge: tan(half fov x) along the camera's right, per unit forward.
            let len = dot(centre, forward);
            assert!((dot(dx, right) / len - view.tan_half_x).abs() < 1e-3 && dot(dx, up).abs() / len < 1e-4, "{w}x{h}");
            assert!((dot(dy, up) / len - view.tan_half_y).abs() < 1e-3 && dot(dy, right).abs() / len < 1e-4, "{w}x{h}");
        }
    }

    #[test]
    fn the_skybox_has_no_constants_and_solid_is_one_grey() {
        let t = build_view(&PreviewCamera::default(), 64, 64).transforms.to_constants();
        assert!(Consts::new(Background::Skybox, &t, [0.0; 3], Footing::default(), (64, 64)).is_none());
        let c = Consts::new(Background::Solid { shade: 0.3 }, &t, [0.0; 3], Footing::default(), (64, 64)).unwrap();
        assert_eq!((c.studio, c.horizon), (0.0, [scene_from_display(0.3); 3]));
        let s = Consts::new(Background::Studio { grid: true }, &t, [0.0; 3], Footing::default(), (64, 64)).unwrap();
        assert_eq!((s.studio, s.grid, s.shadow), (1.0, 1.0, STUDIO_SHADOW));
        assert!(s.zenith[0] < s.horizon[0] && s.horizon[0] < s.floor_tone[0], "a backdrop darkening upwards over a lighter floor");
        assert!(!Background::Studio { grid: false }.shows_sky() && Background::Skybox.shows_sky());
    }

    const W: u32 = 64;
    const H: u32 = 48;

    /// The HDR lit buffer's pixels as rgb (R11G11B10).
    fn hdr_pixels(gpu: &Gpu, t: &TargetSet) -> Vec<[f32; 3]> {
        let hdr = t.get(id::HDR).unwrap();
        let texture: ID3D11Texture2D = windows::core::Interface::cast(&hdr.resource).unwrap();
        let read = read_subresource(gpu.device(), gpu.context(), &texture, 0, 0).unwrap();
        (0..(t.width * t.height) as usize)
            .map(|i| {
                let at = (i / t.width as usize) * read.row_pitch as usize + (i % t.width as usize) * 4;
                let (r, g, b) = crate::gpu::unpack_r11g11b10(u32::from_le_bytes([read.data[at], read.data[at + 1], read.data[at + 2], read.data[at + 3]]));
                [r, g, b]
            })
            .collect()
    }

    fn model(x: u32, y: u32) -> bool {
        (24..40).contains(&x) && (14..30).contains(&y)
    }

    /// A lit buffer holding the clear colour, and a "model" (depth 0.5) in a block in the middle.
    fn scene(gpu: &Gpu, w: u32, h: u32) -> (TargetSet, GpuTexture) {
        let t = TargetSet::new(gpu.device(), w, h);
        // SAFETY: a live view of this device.
        unsafe { gpu.context().ClearRenderTargetView(t.get(id::HDR).unwrap().rtv().unwrap(), &crate::passes::frame::CLEAR_COLOR) };
        let depths: Vec<u8> = (0..w * h).flat_map(|i| (if model(i % w, i / w) { 0.5f32 } else { 0.0 }).to_le_bytes()).collect();
        let depth = GpuTexture::from_data(gpu.device(), &TextureData::single_2d(DXGI_FORMAT_R32_FLOAT, w, h, &depths), None, "depth").unwrap();
        (t, depth)
    }

    fn draw(gpu: &Gpu, pass: &BackgroundPass, background: Background, camera: &PreviewCamera, (w, h): (u32, u32)) -> Vec<[f32; 3]> {
        let (t, depth) = scene(gpu, w, h);
        let view = build_view(camera, w, h);
        let footing = Footing { floor_z: 0.0, centre: [0.0; 2], radius: 20.0 };
        let c = Consts::new(background, &view.transforms.to_constants(), camera.position, footing, (w, h)).unwrap();
        pass.run(gpu.context(), &t, depth.srv().unwrap(), &c).unwrap();
        hdr_pixels(gpu, &t)
    }

    fn near(a: [f32; 3], b: [f32; 3], by: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() <= by)
    }

    #[test]
    fn solid_fills_every_uncovered_pixel_with_its_grey_and_leaves_the_model_alone() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = BackgroundPass::new(gpu.device()).unwrap();
        let grey = scene_from_display(0.4);
        let px = draw(&gpu, &pass, Background::Solid { shade: 0.4 }, &PreviewCamera::default(), (W, H));
        let clear = [crate::passes::frame::CLEAR_COLOR[0], crate::passes::frame::CLEAR_COLOR[1], crate::passes::frame::CLEAR_COLOR[2]];
        for y in 0..H {
            for x in 0..W {
                let p = px[(y * W + x) as usize];
                if model(x, y) {
                    assert!(near(p, clear, 0.01), "the model's pixel ({x}, {y}) is not the background's: {p:?}");
                } else {
                    assert!(near(p, [grey; 3], grey * 0.02 + 1e-3), "({x}, {y}): {p:?} is not {grey}");
                }
            }
        }
    }

    #[test]
    fn the_studio_has_a_floor_below_the_horizon_a_shadow_under_the_model_and_a_backdrop_above() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = BackgroundPass::new(gpu.device()).unwrap();
        // 60 units up, 87 back from the model, 15° down: the horizon near the top, the model's foot at the bottom.
        let camera = PreviewCamera { position: [-87.0, 0.0, 60.0], pitch: 15.0, yaw: 0.0, roll: 0.0, fov: 65.0 };
        let (w, h) = (128, 192);
        let horizon = ((1.0 - 15f32.to_radians().tan() / camera.tan_half_fov_y()) * 0.5 * h as f32) as u32;
        let px = draw(&gpu, &pass, Background::Studio { grid: false }, &camera, (w, h));
        let at = |x: u32, y: u32| px[(y * w + x) as usize];
        let neutral = |p: [f32; 3]| (p[0] - p[1]).abs() < 0.01 && (p[1] - p[2]).abs() < 0.01;
        assert!((0..h).all(|y| neutral(at(2, y))), "every shade is grey");
        // The backdrop darkens upwards to the top row.
        assert!(at(2, 0)[0] < at(2, horizon - 2)[0], "overhead is darker than at the horizon (row {horizon})");
        // The floor near the camera is lighter than the horizon; the shadow under the model darker than the floor
        // beside it. Straight down the middle column the bottom row is nearest the model's foot.
        let floor_edge = at(2, h - 1)[0];
        assert!(floor_edge > scene_from_display(STUDIO_HORIZON) * 0.98, "the near floor is the floor's grey: {floor_edge}");
        let under = at(w / 2, h - 1)[0];
        assert!(under < floor_edge * 0.97, "a contact shadow under the model: {under} beside {floor_edge}");
        // Nothing is the clear colour any more outside the model.
        assert!(px.iter().enumerate().filter(|(i, _)| !model(*i as u32 % w, *i as u32 / w)).all(|(_, p)| neutral(*p)));

        // The grid draws faint lines on the floor and leaves the backdrop alone.
        let grid = draw(&gpu, &pass, Background::Studio { grid: true }, &camera, (w, h));
        let (mut floor_changed, mut sky_changed) = (0, 0);
        for (i, (a, b)) in px.iter().zip(&grid).enumerate() {
            let y = i as u32 / w;
            if a != b {
                if y > horizon + 1 {
                    floor_changed += 1;
                } else if y + 1 < horizon {
                    sky_changed += 1;
                }
            }
            assert!(b[0] <= a[0] + 1e-3 && b[0] >= a[0] * 0.8, "lines only darken, and only a little");
        }
        assert!(floor_changed > 0 && sky_changed == 0, "{floor_changed} floor pixels, {sky_changed} above the horizon");

        // From under the floor there is only the backdrop: nothing below the horizon is lighter than it.
        let below = PreviewCamera { position: [-100.0, 0.0, -30.0], ..camera };
        let px = draw(&gpu, &pass, Background::Studio { grid: true }, &below, (w, h));
        let lightest = scene_from_display(STUDIO_HORIZON) * 1.02;
        assert!(px.iter().enumerate().filter(|(i, _)| !model(*i as u32 % w, *i as u32 / w)).all(|(_, p)| p[0] <= lightest), "no floor seen from below");
    }

    #[test]
    fn a_resized_target_is_filled_edge_to_edge() {
        let gpu = Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device");
        let pass = BackgroundPass::new(gpu.device()).unwrap();
        for size in [(W, H), (97, 31), (31, 97)] {
            let px = draw(&gpu, &pass, Background::Studio { grid: true }, &PreviewCamera::default(), size);
            let clear = crate::passes::frame::CLEAR_COLOR;
            let stray = px.iter().enumerate().filter(|(i, p)| !model(*i as u32 % size.0, *i as u32 / size.0) && near(**p, [clear[0], clear[1], clear[2]], 0.005)).count();
            assert_eq!(stray, 0, "{size:?}: no pixel keeps the clear colour");
        }
    }
}
