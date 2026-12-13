//! ToolsGfx's render-target table (`gRenderTargets[85]`, `Gfx_InitRenderTargetFormatTable` 0x1407e9d20) and a
//! window-sized set of them made on first use (C# `RenderTargetTable`, `RenderTargetPool`): the preview touches ~30 of
//! the 85. Each viewport keeps its own set, dropped on resize.

use std::cell::OnceCell;

use anyhow::{Context as _, Result};
use windows::Win32::Graphics::Direct3D11::{D3D11_RESOURCE_MISC_GENERATE_MIPS, ID3D11DepthStencilView, ID3D11Device};
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::gpu::{GpuTexture, TargetDesc, TextureKind};

/// One table entry. Sizes are relative to the window: divisor n → ceil(W/n) × ceil(H/n), at least 1.
#[derive(Clone, Copy, Debug)]
pub struct TargetInfo {
    pub id: usize,
    pub role: &'static str,
    pub texture: DXGI_FORMAT,
    pub rtv: DXGI_FORMAT,
    pub srv: DXGI_FORMAT,
    pub uav: DXGI_FORMAT,
    pub divisor: u32,
    pub kind: TextureKind,
    pub depth_or_array: u32,
}

impl TargetInfo {
    pub fn size_for(&self, width: u32, height: u32) -> (u32, u32) {
        (width.div_ceil(self.divisor).max(1), height.div_ceil(self.divisor).max(1))
    }

    pub fn desc_for(&self, width: u32, height: u32) -> TargetDesc {
        let (w, h) = self.size_for(width, height);
        let mut d = TargetDesc::new(self.texture, w, h);
        d.rtv = self.rtv;
        d.srv = self.srv;
        d.uav = self.uav;
        d.kind = self.kind;
        d.depth_or_array = self.depth_or_array;
        d
    }
}

/// The ids the preview's passes use.
pub mod id {
    pub const GBUFFER_ALBEDO: usize = 0;
    pub const GBUFFER_REFLECTANCE_OCCLUSION: usize = 1;
    pub const GBUFFER_NORMAL_GLOSS: usize = 2;
    pub const GBUFFER_EXTRA: usize = 3;
    pub const LIGHT_CULL: usize = 4;
    pub const PROBE_CULL: usize = 5;
    pub const DECAL_CULL: usize = 6;
    pub const SSAO: usize = 7;
    pub const HEMI_AO_DEPTH_2X: usize = 8;
    pub const HEMI_AO_DEPTH_4X: usize = 9;
    pub const HEMI_AO_DEPTH_2X_ATLAS: usize = 12;
    pub const HEMI_AO_DEPTH_4X_ATLAS: usize = 13;
    pub const HEMI_AO_OCCLUSION_2X_INTERLEAVED: usize = 16;
    pub const HEMI_AO_OCCLUSION_4X_INTERLEAVED: usize = 17;
    pub const HEMI_AO_OCCLUSION_4X: usize = 21;
    pub const OIT_HEAD: usize = 27;
    pub const OIT_FRAGMENTS: usize = 28;
    pub const OIT_ACCUM: usize = 29;
    pub const TONEMAP_OUTPUT: usize = 30;
    pub const SMAA_EDGES: usize = 31;
    pub const SMAA_BLEND_WEIGHTS: usize = 32;
    pub const HDR: usize = 33;
    pub const HDR_COPY: usize = 34;
    pub const HDR_RESOLVED: usize = 35;
    /// 36..43 = /2 … /256.
    pub const EXPOSURE_CHAIN_FIRST: usize = 36;
    pub const LENS_FLARE: usize = 55;
    pub const COUNT: usize = 85;
}

/// The skybox blur's pyramid (`passes::sky_blur`): level 0 at the window's size, each next one half the one before.
pub const SKY_BLUR_LEVELS: usize = 9;

const R11G11B10: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;
const NONE: DXGI_FORMAT = DXGI_FORMAT_UNKNOWN;

fn e(id: usize, role: &'static str, f: [DXGI_FORMAT; 4], divisor: u32) -> TargetInfo {
    TargetInfo { id, role, texture: f[0], rtv: f[1], srv: f[2], uav: f[3], divisor, kind: TextureKind::Texture2D, depth_or_array: 1 }
}

fn e3(id: usize, role: &'static str, f: [DXGI_FORMAT; 4], divisor: u32, kind: TextureKind, n: u32) -> TargetInfo {
    TargetInfo { kind, depth_or_array: n, ..e(id, role, f, divisor) }
}

fn table() -> Vec<TargetInfo> {
    use TextureKind::{Texture2DArray as Arr, Texture3D as T3};
    let rgba8 = DXGI_FORMAT_R8G8B8A8_UNORM;
    let r16f = DXGI_FORMAT_R16_FLOAT;
    let r8 = DXGI_FORMAT_R8_UNORM;
    let r32u = DXGI_FORMAT_R32_UINT;
    let rgba16f = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let r10 = DXGI_FORMAT_R10G10B10A2_UNORM;
    let r10t = DXGI_FORMAT_R10G10B10A2_TYPELESS;
    let srgb = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
    let mut t = Vec::with_capacity(id::COUNT);
    t.push(e(0, "gbuffer albedo (t0)", [DXGI_FORMAT_R8G8B8A8_TYPELESS, srgb, srgb, r32u], 1));
    t.push(e(1, "gbuffer reflectance/occlusion (t2)", [r10t, r10, r10, r10], 1));
    t.push(e(2, "gbuffer normal/gloss (t1)", [r10t, r10, r10, r10], 1));
    // The "GBuffer Decal" stage copies RT2 here and reads it as t55 gResolvedNormalTexture.
    t.push(e(3, "gbuffer extra / resolved normal (decals)", [r10t, r10, r10, NONE], 1));
    for (i, role) in [(4, "light cull"), (5, "probe cull"), (6, "forward-decal cull")] {
        t.push(e3(i, role, [r32u, NONE, r32u, r32u], 64, T3, 256));
    }
    t.push(e(7, "SSAO result", [r8, r8, r8, r8], 2));
    t.push(e(8, "HemiAO DS2x", [r16f, r16f, r16f, r16f], 2));
    t.push(e(9, "HemiAO DS4x", [r16f, r16f, r16f, r16f], 4));
    t.push(e(10, "HemiAO DS8x", [r16f, r16f, r16f, r16f], 8));
    t.push(e(11, "HemiAO DS16x", [r16f, r16f, r16f, r16f], 16));
    t.push(e3(12, "HemiAO DS2xAtlas", [r16f, NONE, r16f, r16f], 8, Arr, 16));
    t.push(e3(13, "HemiAO DS4xAtlas", [r16f, NONE, r16f, r16f], 16, Arr, 16));
    t.push(e3(14, "HemiAO DS8xAtlas", [r16f, NONE, r16f, r16f], 32, Arr, 16));
    t.push(e3(15, "HemiAO DS16xAtlas", [r16f, NONE, r16f, r16f], 64, Arr, 16));
    let ao_div = [2, 4, 8, 16];
    for i in 16..=26 {
        t.push(e(i, "HemiAO AO", [r8, r8, r8, r8], ao_div[(i - 16) % 4]));
    }
    t.push(e(27, "OIT head", [r32u, NONE, r32u, r32u], 1));
    let rg32u = DXGI_FORMAT_R32G32_UINT;
    t.push(e3(28, "OIT fragments", [rg32u, NONE, rg32u, rg32u], 1, Arr, 9));
    t.push(e(29, "OIT accumulation", [rgba16f, rgba16f, rgba16f, rgba16f], 1));
    t.push(e(30, "tonemap output / SMAA input", [rgba8, rgba8, rgba8, NONE], 1));
    let rg8 = DXGI_FORMAT_R8G8_UNORM;
    t.push(e(31, "SMAA edges", [rg8, rg8, rg8, NONE], 1));
    t.push(e(32, "SMAA blend weights", [rgba8, rgba8, rgba8, NONE], 1));
    t.push(e(33, "HDR lit buffer", [R11G11B10; 4], 1));
    t.push(e(34, "HDR copy", [R11G11B10; 4], 1));
    t.push(e(35, "HDR OIT/SSS result", [R11G11B10; 4], 1));
    for i in 0..8 {
        t.push(e(36 + i, "exposure downsample", [R11G11B10, R11G11B10, R11G11B10, NONE], 2 << i));
    }
    for i in 0..8 {
        t.push(e(44 + i, "second downsample chain", [R11G11B10, R11G11B10, R11G11B10, NONE], 2 << i));
    }
    t.push(e(52, "underwater", [r8, r8, r8, NONE], 2));
    t.push(e(53, "underwater", [r10, r10, r10, NONE], 2));
    t.push(e(54, "underwater", [r10, r10, r10, NONE], 2));
    t.push(e(55, "lens flare / bloom0", [R11G11B10, R11G11B10, R11G11B10, NONE], 2));
    let bloom_div = [4, 8, 16, 32, 64];
    for i in 56..=70 {
        let f = if (i - 56) % 3 == 0 { rgba16f } else { R11G11B10 };
        t.push(e(i, "bloom", [f, f, f, NONE], bloom_div[(i - 56) / 3]));
    }
    t.push(e(71, "volumetrics", [rgba16f; 4], 4));
    t.push(e(72, "volumetrics", [rgba16f; 4], 4));
    t.push(e3(73, "VolumetricLightVolume", [rgba16f, NONE, rgba16f, rgba16f], 8, T3, 64));
    let r32f = DXGI_FORMAT_R32_FLOAT;
    t.push(e(74, "volumetric depth", [r32f; 4], 4));
    t.push(e(75, "low-res gbuffer albedo", [DXGI_FORMAT_R8G8B8A8_TYPELESS, srgb, srgb, NONE], 4));
    for (i, role) in [(76, "low-res gbuffer reflectance/occlusion"), (77, "low-res gbuffer normal/gloss"), (78, "low-res gbuffer extra")] {
        t.push(e(i, role, [r10t, r10, r10, NONE], 4));
    }
    for i in 79..=81 {
        t.push(e3(i, "secondary cull", [r32u, NONE, r32u, r32u], 64, T3, 256));
    }
    let rgba32f = DXGI_FORMAT_R32G32B32A32_FLOAT;
    for i in 82..=84 {
        t.push(e(i, "cull aux", [rgba32f, NONE, rgba32f, rgba32f], 64));
    }
    t
}

/// The table, built once.
pub fn entries() -> &'static [TargetInfo] {
    static TABLE: std::sync::OnceLock<Vec<TargetInfo>> = std::sync::OnceLock::new();
    TABLE.get_or_init(table)
}

pub fn info(id: usize) -> &'static TargetInfo {
    &entries()[id]
}

/// DS0: D32_FLOAT_S8X24 (typeless R32G8X24, SRV R32_FLOAT_X8X24), window size.
pub fn scene_depth_desc(width: u32, height: u32) -> TargetDesc {
    let mut d = TargetDesc::new(DXGI_FORMAT_R32G8X24_TYPELESS, width, height);
    d.srv = DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS;
    d.dsv = DXGI_FORMAT_D32_FLOAT_S8X24_UINT;
    d
}

/// The window-sized targets of one viewport, made on first use.
pub struct TargetSet {
    device: ID3D11Device,
    pub width: u32,
    pub height: u32,
    targets: Vec<OnceCell<GpuTexture>>,
    scene_depth: OnceCell<GpuTexture>,
    scene_depth_copy: OnceCell<GpuTexture>,
    scene_resolve: OnceCell<GpuTexture>,
    scene_depth_read_only: OnceCell<ID3D11DepthStencilView>,
    sky_blur: Vec<OnceCell<GpuTexture>>,
}

impl TargetSet {
    pub fn new(device: &ID3D11Device, width: u32, height: u32) -> TargetSet {
        TargetSet {
            device: device.clone(),
            width: width.max(1),
            height: height.max(1),
            targets: (0..id::COUNT).map(|_| OnceCell::new()).collect(),
            scene_depth: OnceCell::new(),
            scene_depth_copy: OnceCell::new(),
            scene_resolve: OnceCell::new(),
            scene_depth_read_only: OnceCell::new(),
            sky_blur: (0..SKY_BLUR_LEVELS).map(|_| OnceCell::new()).collect(),
        }
    }

    fn make<'a>(&self, cell: &'a OnceCell<GpuTexture>, desc: impl FnOnce() -> TargetDesc, name: &str) -> Result<&'a GpuTexture> {
        if let Some(t) = cell.get() {
            return Ok(t);
        }
        let t = GpuTexture::target(&self.device, &desc(), name)?;
        Ok(cell.get_or_init(|| t))
    }

    pub fn get(&self, id: usize) -> Result<&GpuTexture> {
        let i = info(id);
        let cell = self.targets.get(id).with_context(|| format!("no render target {id}"))?;
        self.make(cell, || i.desc_for(self.width, self.height), &format!("RT{id} {}", i.role))
    }

    pub fn is_allocated(&self, id: usize) -> bool {
        self.targets.get(id).is_some_and(|c| c.get().is_some())
    }

    /// DS0.
    pub fn scene_depth(&self) -> Result<&GpuTexture> {
        self.make(&self.scene_depth, || scene_depth_desc(self.width, self.height), "DS0 scene depth")
    }

    /// DS0's copy after the sky stage: t43 `gDepthTexture` while DS0 itself is the depth target.
    pub fn scene_depth_copy(&self) -> Result<&GpuTexture> {
        self.make(&self.scene_depth_copy, || scene_depth_desc(self.width, self.height), "DS0 copy")
    }

    /// A mipped copy of the opaque lit scene for a transparent draw that samples `iResolveScene` (not APE's: only
    /// custom shaders read it).
    pub fn scene_resolve(&self) -> Result<&GpuTexture> {
        let (w, h) = (self.width, self.height);
        self.make(
            &self.scene_resolve,
            || {
                let mips = 32 - w.max(h).leading_zeros();
                let mut d = TargetDesc::new(R11G11B10, w, h);
                d.rtv = R11G11B10;
                d.srv = R11G11B10;
                d.mip_levels = mips;
                d.misc = D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32;
                d
            },
            "scene resolve (iResolveScene)",
        )
    }

    /// Level `level` of the skybox blur's pyramid (not APE's): 16-bit float colour premultiplied by its alpha, which
    /// is how much of the pixel is sky. Made on first use, so a viewport that never blurs its sky has none; they go
    /// with the set when the viewport is resized.
    pub fn sky_blur(&self, level: usize) -> Result<&GpuTexture> {
        let cell = self.sky_blur.get(level).with_context(|| format!("no sky blur level {level}"))?;
        let (w, h) = (self.width.div_ceil(1 << level).max(1), self.height.div_ceil(1 << level).max(1));
        self.make(
            cell,
            || {
                let mut d = TargetDesc::new(DXGI_FORMAT_R16G16B16A16_FLOAT, w, h);
                d.rtv = DXGI_FORMAT_R16G16B16A16_FLOAT;
                d.srv = DXGI_FORMAT_R16G16B16A16_FLOAT;
                d
            },
            &format!("sky blur /{}", 1u32 << level),
        )
    }

    pub fn sky_blur_allocated(&self, level: usize) -> bool {
        self.sky_blur.get(level).is_some_and(|c| c.get().is_some())
    }

    /// DS0 with read-only depth and stencil (tested while DS0 is also sampled).
    pub fn scene_depth_read_only(&self) -> Result<&ID3D11DepthStencilView> {
        if let Some(v) = self.scene_depth_read_only.get() {
            return Ok(v);
        }
        let v = self.scene_depth()?.read_only_dsv(&self.device, DXGI_FORMAT_D32_FLOAT_S8X24_UINT)?;
        Ok(self.scene_depth_read_only.get_or_init(|| v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_rnd_38_the_table_has_85_entries_sized_by_divisor() {
        assert_eq!(entries().len(), id::COUNT);
        assert!(entries().iter().enumerate().all(|(i, e)| e.id == i));
        // The captured 1600×861 frame: DS2x 800×431, DS4x 400×216, DS4xAtlas 100×54, light cull 25×14.
        assert_eq!(info(id::HEMI_AO_DEPTH_2X).size_for(1600, 861), (800, 431));
        assert_eq!(info(id::HEMI_AO_DEPTH_4X).size_for(1600, 861), (400, 216));
        assert_eq!(info(id::HEMI_AO_DEPTH_4X_ATLAS).size_for(1600, 861), (100, 54));
        assert_eq!(info(id::LIGHT_CULL).size_for(1600, 861), (25, 14));
        assert_eq!(info(43).size_for(1600, 861), (7, 4));
    }
}
