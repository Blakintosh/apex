//! The 3D side. One render thread owns one D3D11 device and one DirectComposition device. Each window that shows a
//! viewport gets a composition target that is *not* topmost: GPUI's own target on that window is topmost, so its UI
//! (menus, popovers, dialogs, tooltips, overlays) composites over the 3D, and the 3D shows through wherever GPUI
//! leaves the window transparent. Each viewport is a visual with its own composition swap chain, placed in
//! physical pixels of the window's client area, which is the same space GPUI's swap chain covers.
//!
//! Nothing is copied: the swap chain's buffers are what DWM composes.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use glam::{Mat4, Vec3};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use windows::core::{Interface, PCSTR, s};

/// Where a viewport is, in physical pixels of its window's client area.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// An orbit camera, as Apex's preview has: yaw and pitch around a target.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { yaw: 0.8, pitch: 0.45, distance: 60.0, target: Vec3::ZERO }
    }
}

impl Camera {
    fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        self.target + self.distance * Vec3::new(cp * cy, sp, cp * sy)
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.01;
        self.pitch = (self.pitch + dy * 0.01).clamp(-1.55, 1.55);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let forward = (self.target - self.eye()).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let k = self.distance * 0.0016;
        self.target += (-dx * right + dy * up) * k;
    }

    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.86f32.powf(steps)).clamp(2.0, 2000.0);
    }
}

/// What the UI asks of one viewport.
#[derive(Clone, Debug)]
pub struct ViewRequest {
    pub hwnd: isize,
    pub rect: Option<Rect>,
    pub camera: Camera,
    /// Draw every vsync (animated content) rather than only when something changed.
    pub continuous: bool,
    /// Cubes per side of the grid (side² instances).
    pub side: u32,
    pub dirty: bool,
    /// When the oldest change not yet drawn was asked for.
    pub asked: Option<Instant>,
}

/// What the render thread reports back, per viewport.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewStats {
    pub fps: f32,
    /// CPU time to record and submit a frame, ms.
    pub cpu_ms: f32,
    /// Time from the UI's request (camera move, resize) to Present returning, ms; the last one.
    pub latency_ms: f32,
    pub frames: u64,
    pub size: (u32, u32),
}

#[derive(Default)]
struct Shared {
    views: HashMap<u64, ViewRequest>,
    stats: HashMap<u64, ViewStats>,
    /// The adapter and the compositor's refresh rate, for the status bar.
    pub adapter: String,
    pub refresh_hz: f32,
    next_id: u64,
    quit: bool,
    error: Option<String>,
}

/// The handle the UI holds (a GPUI global). Cheap to clone.
#[derive(Clone)]
pub struct Gfx {
    inner: Arc<(Mutex<Shared>, Condvar)>,
}

impl Gfx {
    pub fn start() -> Gfx {
        let inner = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let thread_inner = inner.clone();
        std::thread::Builder::new()
            .name("viewport-render".into())
            .spawn(move || {
                if let Err(e) = render_thread(&thread_inner) {
                    let (lock, _) = &*thread_inner;
                    if let Ok(mut s) = lock.lock() {
                        s.error = Some(format!("{e:#}"));
                    }
                }
            })
            .ok();
        Gfx { inner }
    }

    pub fn add(&self, side: u32) -> u64 {
        self.with(|s| {
            s.next_id += 1;
            let id = s.next_id;
            s.views.insert(id, ViewRequest { hwnd: 0, rect: None, camera: Camera::default(), continuous: false, side, dirty: true, asked: None });
            id
        })
    }

    pub fn remove(&self, id: u64) {
        self.with(|s| {
            s.views.remove(&id);
            s.stats.remove(&id);
        });
    }

    /// Changes one viewport's request and wakes the render thread if anything changed.
    pub fn update(&self, id: u64, change: impl FnOnce(&mut ViewRequest)) {
        self.with(|s| {
            let Some(view) = s.views.get_mut(&id) else { return };
            let before = (view.hwnd, view.rect, view.continuous, view.side);
            let camera = format!("{:?}", view.camera);
            change(view);
            let changed = before != (view.hwnd, view.rect, view.continuous, view.side) || camera != format!("{:?}", view.camera);
            if changed {
                view.dirty = true;
                view.asked.get_or_insert_with(Instant::now);
            }
        });
    }

    pub fn camera(&self, id: u64) -> Camera {
        self.with(|s| s.views.get(&id).map(|v| v.camera).unwrap_or_default())
    }

    pub fn stats(&self, id: u64) -> ViewStats {
        self.with(|s| s.stats.get(&id).copied().unwrap_or_default())
    }

    pub fn error(&self) -> Option<String> {
        self.with(|s| s.error.clone())
    }

    pub fn adapter(&self) -> (String, f32) {
        self.with(|s| (s.adapter.clone(), s.refresh_hz))
    }

    pub fn quit(&self) {
        self.with(|s| s.quit = true);
    }

    fn with<T>(&self, f: impl FnOnce(&mut Shared) -> T) -> T {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let out = f(&mut guard);
        cv.notify_all();
        out
    }
}

// ---- The render thread ----

const SHADER: &str = r#"
cbuffer Frame : register(b0) {
    float4x4 view_proj;
    float4 params; // x: side, y: time, z: spacing, w: animate
};
struct VsOut { float4 pos : SV_Position; float3 normal : NORMAL; float3 color : COLOR; };
static const float3 N[6] = { float3(1,0,0), float3(-1,0,0), float3(0,1,0), float3(0,-1,0), float3(0,0,1), float3(0,0,-1) };
static const float3 T[6] = { float3(0,1,0), float3(0,1,0), float3(0,0,1), float3(0,0,1), float3(1,0,0), float3(1,0,0) };
static const float2 Q[6] = { float2(-1,-1), float2(1,-1), float2(1,1), float2(-1,-1), float2(1,1), float2(-1,1) };
VsOut vs(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    uint face = vid / 6;
    float3 n = N[face];
    float3 t = T[face];
    float3 b = cross(n, t);
    float2 q = Q[vid % 6];
    float3 local = (n + q.x * t + q.y * b) * 0.5;
    float side = params.x;
    float x = (float)(iid % (uint)side);
    float z = (float)(iid / (uint)side);
    float h = params.w * sin(params.y * 1.7 + x * 0.35) * cos(params.y * 1.1 + z * 0.27) * 2.0;
    float3 centre = float3((x - side * 0.5) * params.z, h, (z - side * 0.5) * params.z);
    VsOut o;
    o.pos = mul(view_proj, float4(centre + local, 1));
    o.normal = n;
    o.color = float3(0.35 + 0.6 * x / side, 0.45, 0.35 + 0.6 * z / side);
    return o;
}
float4 ps(VsOut i) : SV_Target {
    float3 l = normalize(float3(0.4, 0.8, 0.3));
    float d = saturate(dot(normalize(i.normal), l)) * 0.8 + 0.2;
    return float4(i.color * d, 1);
}
"#;

#[repr(C)]
struct FrameConstants {
    view_proj: [f32; 16],
    params: [f32; 4],
}

struct Device {
    adapter: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    raster: ID3D11RasterizerState,
    constants: ID3D11Buffer,
}

/// One window's composition target and the container its viewports hang off.
struct WindowTarget {
    _target: IDCompositionTarget,
    root: IDCompositionVisual,
}

struct View {
    hwnd: isize,
    visual: IDCompositionVisual,
    swap: IDXGISwapChain2,
    waitable: HANDLE,
    rtv: Option<ID3D11RenderTargetView>,
    dsv: Option<ID3D11DepthStencilView>,
    size: (u32, u32),
    placed: Option<Rect>,
    frames_since: u32,
    since: Instant,
}

fn render_thread(inner: &Arc<(Mutex<Shared>, Condvar)>) -> Result<()> {
    let dev = Device::new()?;
    let (lock, cv) = &**inner;
    {
        let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.adapter = dev.adapter.clone();
        s.refresh_hz = refresh_hz();
    }
    let mut windows: HashMap<isize, WindowTarget> = HashMap::new();
    let mut views: HashMap<u64, View> = HashMap::new();
    let start = Instant::now();
    loop {
        // Wait until some view needs a frame (or any view is continuous).
        let requests = {
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            loop {
                if s.quit {
                    return Ok(());
                }
                let busy = s.views.values().any(|v| v.dirty || (v.continuous && v.rect.is_some()))
                    || views.keys().any(|id| !s.views.contains_key(id));
                if busy {
                    break;
                }
                s = cv.wait_timeout(s, Duration::from_millis(250)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            let requests: Vec<(u64, ViewRequest)> = s.views.iter().map(|(id, v)| (*id, v.clone())).collect();
            for v in s.views.values_mut() {
                v.dirty = false;
                v.asked = None;
            }
            requests
        };

        // Views the UI dropped.
        let live: Vec<u64> = requests.iter().map(|(id, _)| *id).collect();
        views.retain(|id, view| {
            let keep = live.contains(id);
            if !keep && let Some(w) = windows.get(&view.hwnd) {
                // SAFETY: both visuals are live DirectComposition objects on this thread's device.
                unsafe { w.root.RemoveVisual(&view.visual) }.ok();
            }
            keep
        });

        let mut commit = false;
        let mut presented: Vec<(u64, f32, (u32, u32), Option<Instant>)> = Vec::new();
        for (id, req) in &requests {
            if req.hwnd == 0 {
                continue;
            }
            if !windows.contains_key(&req.hwnd) {
                windows.insert(req.hwnd, WindowTarget::new(&dev, req.hwnd)?);
            }
            if !views.contains_key(id) {
                let view = View::new(&dev, req.hwnd)?;
                let target = windows.get(&req.hwnd).context("target")?;
                // SAFETY: live DirectComposition visuals on this device.
                unsafe { target.root.AddVisual(&view.visual, true, None::<&IDCompositionVisual>) }?;
                views.insert(*id, view);
                commit = true;
            }
            let view = views.get_mut(id).context("view")?;
            if view.placed != req.rect {
                view.place(&dev, req.rect)?;
                commit = true;
            }
            let Some(rect) = req.rect else { continue };
            if rect.w == 0 || rect.h == 0 {
                continue;
            }
            view.wait();
            let t0 = Instant::now();
            let time = start.elapsed().as_secs_f32();
            view.draw(&dev, req, time)?;
            let cpu = t0.elapsed().as_secs_f32() * 1000.0;
            view.present()?;
            presented.push((*id, cpu, view.size, req.asked));
        }
        if commit {
            // After Present, so a moved or resized viewport shows its new frame in its new place together.
            // SAFETY: the device is live.
            unsafe { dev.dcomp.Commit() }?;
        }

        let now = Instant::now();
        let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (id, cpu, size, asked) in presented {
            let Some(view) = views.get_mut(&id) else { continue };
            view.frames_since += 1;
            let stats = s.stats.entry(id).or_default();
            stats.frames += 1;
            stats.cpu_ms = cpu;
            stats.size = size;
            if let Some(at) = asked {
                stats.latency_ms = now.duration_since(at).as_secs_f32() * 1000.0;
            }
            let elapsed = now.duration_since(view.since).as_secs_f32();
            if elapsed >= 0.5 {
                stats.fps = view.frames_since as f32 / elapsed;
                view.frames_since = 0;
                view.since = now;
            }
        }
    }
}

impl Device {
    fn new() -> Result<Device> {
        let mut device = None;
        let mut context = None;
        // SAFETY: out-parameters are valid; BGRA support is required for DirectComposition.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .context("D3D11CreateDevice")?;
        let device: ID3D11Device = device.context("no device")?;
        let context = context.context("no context")?;
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: plain COM calls on live objects.
        let adapter = unsafe { dxgi.GetAdapter()? };
        let desc = unsafe { adapter.GetDesc()? };
        let name = String::from_utf16_lossy(&desc.Description).trim_matches(char::from(0)).to_string();
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent()? };
        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }.context("DCompositionCreateDevice")?;

        let vs_code = compile(s!("vs"), s!("vs_5_0"))?;
        let ps_code = compile(s!("ps"), s!("ps_5_0"))?;
        let mut vs = None;
        let mut ps = None;
        let mut raster = None;
        let mut constants = None;
        // SAFETY: valid descriptors and out-parameters.
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<FrameConstants>() as u32,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
        }
        Ok(Device {
            adapter: name,
            device,
            context,
            factory,
            dcomp,
            vs: vs.context("vs")?,
            ps: ps.context("ps")?,
            raster: raster.context("raster")?,
            constants: constants.context("constants")?,
        })
    }
}

/// The compositor's refresh rate (what DWM presents at).
fn refresh_hz() -> f32 {
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    let mut info = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    // SAFETY: a valid out-parameter with its size set; null HWND means the whole desktop.
    if unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.is_err() || info.rateRefresh.uiDenominator == 0 {
        return 0.0;
    }
    info.rateRefresh.uiNumerator as f32 / info.rateRefresh.uiDenominator as f32
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code = None;
    let mut errors = None;
    // SAFETY: the source pointer and length describe SHADER; out-parameters are valid.
    let result = unsafe {
        D3DCompile(SHADER.as_ptr().cast::<c_void>(), SHADER.len(), None, None, None, entry, target, 0, 0, &mut code, Some(&mut errors))
    };
    let bytes = |b: &ID3DBlob| -> Vec<u8> {
        // SAFETY: the blob owns this many bytes at this pointer.
        unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec() }
    };
    if let Err(e) = result {
        let log = errors.as_ref().map(|b| String::from_utf8_lossy(&bytes(b)).into_owned()).unwrap_or_default();
        return Err(anyhow!("shader: {e}: {log}"));
    }
    Ok(bytes(&code.context("no code")?))
}

impl WindowTarget {
    fn new(dev: &Device, hwnd: isize) -> Result<WindowTarget> {
        let hwnd = HWND(hwnd as *mut c_void);
        // SAFETY: `hwnd` is the GPUI window that asked for this viewport. `false`: under GPUI's topmost target.
        let target = unsafe { dev.dcomp.CreateTargetForHwnd(hwnd, false) }.context("CreateTargetForHwnd")?;
        let root = unsafe { dev.dcomp.CreateVisual() }?;
        unsafe { target.SetRoot(&root) }?;
        Ok(WindowTarget { _target: target, root })
    }
}

impl View {
    fn new(dev: &Device, hwnd: isize) -> Result<View> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 8,
            Height: 8,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };
        // SAFETY: valid descriptor; the device is live.
        let swap: IDXGISwapChain1 = unsafe { dev.factory.CreateSwapChainForComposition(&dev.device, &desc, None) }?;
        let swap: IDXGISwapChain2 = swap.cast()?;
        unsafe { swap.SetMaximumFrameLatency(1) }?;
        let waitable = unsafe { swap.GetFrameLatencyWaitableObject() };
        let visual = unsafe { dev.dcomp.CreateVisual() }?;
        unsafe { visual.SetContent(&swap) }?;
        Ok(View { hwnd, visual, swap, waitable, rtv: None, dsv: None, size: (0, 0), placed: None, frames_since: 0, since: Instant::now() })
    }

    /// Moves the visual and resizes the swap chain to `rect` (hidden when None).
    fn place(&mut self, dev: &Device, rect: Option<Rect>) -> Result<()> {
        self.placed = rect;
        let Some(r) = rect else {
            // Off the window: GPUI paints over the hole anyway once the viewport is gone.
            // SAFETY: live visual.
            unsafe { self.visual.SetOffsetX2(-100_000.0)? };
            return Ok(());
        };
        // SAFETY: live visual.
        unsafe {
            self.visual.SetOffsetX2(r.x as f32)?;
            self.visual.SetOffsetY2(r.y as f32)?;
        }
        let size = (r.w.max(1), r.h.max(1));
        if size != self.size || self.rtv.is_none() {
            self.rtv = None;
            self.dsv = None;
            // SAFETY: no views of the buffers are alive.
            unsafe {
                self.swap.ResizeBuffers(
                    2,
                    size.0,
                    size.1,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0),
                )?;
                let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
                let mut rtv = None;
                dev.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                let mut depth = None;
                dev.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: size.0,
                        Height: size.1,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_D32_FLOAT,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_DEPTH_STENCIL.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut depth),
                )?;
                let mut dsv = None;
                dev.device.CreateDepthStencilView(&depth.context("depth")?, None, Some(&mut dsv))?;
                self.rtv = rtv;
                self.dsv = dsv;
            }
            self.size = size;
        }
        Ok(())
    }

    fn wait(&self) {
        // SAFETY: the waitable belongs to this swap chain. A timeout just means we draw anyway.
        unsafe { WaitForSingleObjectEx(self.waitable, 100, true) };
    }

    fn draw(&self, dev: &Device, req: &ViewRequest, time: f32) -> Result<()> {
        let (Some(rtv), Some(dsv)) = (&self.rtv, &self.dsv) else { return Ok(()) };
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        let proj = Mat4::perspective_rh(50f32.to_radians(), aspect, 0.5, 5000.0);
        let view = Mat4::look_at_rh(req.camera.eye(), req.camera.target, Vec3::Y);
        let constants = FrameConstants {
            view_proj: (proj * view).to_cols_array(),
            params: [req.side as f32, time, 1.6, if req.continuous { 1.0 } else { 0.0 }],
        };
        let ctx = &dev.context;
        // SAFETY: all objects are live and belong to this device; the mapped pointer is written within its size.
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&dev.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(&constants, mapped.pData.cast::<FrameConstants>(), 1);
            ctx.Unmap(&dev.constants, 0);

            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), dsv);
            ctx.ClearRenderTargetView(rtv, &[0.10, 0.11, 0.13, 1.0]);
            ctx.ClearDepthStencilView(dsv, D3D11_CLEAR_DEPTH.0 as u32, 1.0, 0);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.RSSetState(&dev.raster);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&dev.vs, None);
            ctx.PSSetShader(&dev.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(dev.constants.clone())]));
            ctx.DrawInstanced(36, req.side * req.side, 0, 0);
        }
        Ok(())
    }

    fn present(&self) -> Result<()> {
        // SAFETY: live swap chain. Sync interval 1: one frame per vsync at most.
        unsafe { self.swap.Present(1, DXGI_PRESENT(0)) }.ok()?;
        Ok(())
    }
}
