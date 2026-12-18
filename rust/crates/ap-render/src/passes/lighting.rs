//! The scene-lighting inputs of one lighting state on the GPU (C# `LedLightingResources`, `SceneLightingResources`,
//! `ForwardLighting`): t40 sun shadow tree, t46–48 ambient-cube volumes, t51 reflection cube, t44 env BRDF from
//! assetviewer.led. The preview has no local lights, probes, decals, cookies or spot/omni shadows, so t21–t24 are
//! zero buffers of APE's sizes and t50/t52/t53 small black textures.

use std::borrow::Cow;

use anyhow::Result;
use ap_render_data::assets::CachedImage;
use ap_render_data::lighting::PreviewLighting;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11ShaderResourceView};
use windows::Win32::Graphics::Dxgi::Common::*;

use super::context::RenderContext;
use crate::gpu::{GpuBuffer, GpuTexture, TextureData, TextureKind, bytes_of_slice, format::pitch, format::mip_dimension};
use crate::shaders::ShaderBindings;
use crate::states::code_samplers;

/// APE's code structured buffers (elements): cull constants, lights, probes, probe blends.
pub const CULL_CONSTANT_COUNT: usize = 2810;
pub const LIGHT_COUNT: usize = 2048;
pub const PROBE_COUNT: usize = 250;
pub const PROBE_BLEND_COUNT: usize = 750;

/// The zero buffers and black textures standing in for what the preview hasn't got: the same for every state, one
/// set per device.
pub struct UnusedInputs {
    pub cull_constants: GpuBuffer,
    pub lights: GpuBuffer,
    pub probes: GpuBuffer,
    pub probe_blends: GpuBuffer,
    pub cookies: GpuTexture,
    pub spot: GpuTexture,
    pub omni_array: ID3D11ShaderResourceView,
    _omni: GpuTexture,
}

impl UnusedInputs {
    pub fn new(device: &ID3D11Device) -> Result<UnusedInputs> {
        let zeros = vec![0u8; 512 * 512 * 4];
        let zero = |count: usize, stride: usize, name: &str| GpuBuffer::structured(device, &zeros[..count * stride], stride, false, name);
        let cookies = GpuTexture::from_data(
            device,
            &TextureData {
                format: DXGI_FORMAT_R8G8B8A8_UNORM,
                width: 512,
                height: 512,
                depth: 1,
                array_size: 1,
                mip_levels: 1,
                kind: TextureKind::Texture2DArray,
                subresources: vec![&zeros],
            },
            None,
            "t50 gCookieArray (unused)",
        )?;
        let texel = &zeros[..2];
        let spot = GpuTexture::from_data(
            device,
            &TextureData {
                format: DXGI_FORMAT_R16_UNORM,
                width: 1,
                height: 1,
                depth: 1,
                array_size: 1,
                mip_levels: 1,
                kind: TextureKind::Texture2DArray,
                subresources: vec![texel],
            },
            None,
            "t52 spot shadows (unused)",
        )?;
        let omni = GpuTexture::from_data(
            device,
            &TextureData {
                format: DXGI_FORMAT_R16_UNORM,
                width: 1,
                height: 1,
                depth: 1,
                array_size: 6,
                mip_levels: 1,
                kind: TextureKind::TextureCube,
                subresources: vec![texel; 6],
            },
            None,
            "t53 omni shadows (unused)",
        )?;
        Ok(UnusedInputs {
            cull_constants: zero(CULL_CONSTANT_COUNT, 80, "t21 gCullConstants")?,
            lights: zero(LIGHT_COUNT, 224, "t22 gLights")?,
            probes: zero(PROBE_COUNT, 224, "t23 gProbes")?,
            probe_blends: zero(PROBE_BLEND_COUNT, 96, "t24 gReflectionProbeBlends")?,
            cookies,
            spot,
            omni_array: omni.cube_array_srv(device, DXGI_FORMAT_R16_UNORM)?,
            _omni: omni,
        })
    }
}

/// One state's lighting textures.
pub struct LightingResources {
    pub sun_shadow_tree: GpuBuffer,
    pub env_brdf: GpuTexture,
    pub probe_volumes: [GpuTexture; 3],
    pub reflection: ID3D11ShaderResourceView,
    _reflection_cube: GpuTexture,
}

impl LightingResources {
    pub fn new(device: &ID3D11Device, state: &PreviewLighting, env_brdf: &CachedImage) -> Result<LightingResources> {
        let sst = GpuBuffer::structured(device, bytes_of_slice(state.sun_shadow_tree()), 4, false, "t40 gSunShadowTree")?;
        let vols = state.probe_volumes();
        let volume = |i: usize, name: &str| -> Result<GpuTexture> {
            let v = &vols[i];
            let data = TextureData::from_contiguous(DXGI_FORMAT_BC6H_UF16, TextureKind::Texture3D, (v.width as u32, v.height as u32, v.depth as u32), 1, 1, v.data)?;
            GpuTexture::from_data(device, &data, None, name)
        };
        let probe_volumes = [volume(0, "t46 gProbeXArray")?, volume(1, "t47 gProbeYArray")?, volume(2, "t48 gProbeZArray")?];
        let r = state.reflection();
        let mips = r.mip_count() as u32;
        let size = r.face_size as u32;
        let mut subs: Vec<Cow<'_, [u8]>> = Vec::new();
        for f in 0..6 {
            for (m, mip) in r.mips.iter().enumerate().take(mips as usize) {
                subs.push(padded(&mip[f], DXGI_FORMAT_BC6H_UF16, mip_dimension(size, m as u32), mip_dimension(size, m as u32)));
            }
        }
        let cube = GpuTexture::from_data(
            device,
            &TextureData {
                format: DXGI_FORMAT_BC6H_UF16,
                width: size,
                height: size,
                depth: 1,
                array_size: 6,
                mip_levels: mips,
                kind: TextureKind::TextureCube,
                subresources: subs.iter().map(|c| c.as_ref()).collect(),
            },
            None,
            "t51 gReflectionProbeArray",
        )?;
        let reflection = cube.cube_array_srv(device, DXGI_FORMAT_BC6H_UF16)?;
        Ok(LightingResources {
            sun_shadow_tree: sst,
            env_brdf: upload_image(device, env_brdf, "t44 $env_brdf_generic")?,
            probe_volumes,
            reflection,
            _reflection_cube: cube,
        })
    }
}

/// `data` as a subresource of `format` at `w`×`h`: as it is when long enough, else zero-padded (a cache level shorter
/// than D3D reads would be read past its end).
pub fn padded(data: &[u8], format: DXGI_FORMAT, w: u32, h: u32) -> Cow<'_, [u8]> {
    let (_, slice, _) = pitch(format, w, h);
    if data.len() >= slice as usize {
        Cow::Borrowed(data)
    } else {
        let mut v = data.to_vec();
        v.resize(slice as usize, 0);
        Cow::Owned(v)
    }
}

/// An image-cache image on the GPU (faces × mips), its view in the cache's own format.
pub fn upload_image(device: &ID3D11Device, image: &CachedImage, name: &str) -> Result<GpuTexture> {
    let format = DXGI_FORMAT(image.dxgi_format as i32);
    let (w, h) = (image.width().max(1) as u32, image.height().max(1) as u32);
    let mips = image.mip_count() as u32;
    let mut subs: Vec<Cow<'_, [u8]>> = Vec::new();
    for face in &image.faces {
        for (m, level) in face.iter().enumerate() {
            subs.push(padded(&level.data, format, mip_dimension(w, m as u32), mip_dimension(h, m as u32)));
        }
    }
    let kind = if image.is_cube {
        TextureKind::TextureCube
    } else if image.array_size() > 1 {
        TextureKind::Texture2DArray
    } else {
        TextureKind::Texture2D
    };
    let data = TextureData {
        format,
        width: w,
        height: h,
        depth: 1,
        array_size: image.array_size() as u32,
        mip_levels: mips,
        kind,
        subresources: subs.iter().map(|c| c.as_ref()).collect(),
    };
    GpuTexture::from_data(device, &data, None, name)
}

/// The scene-lighting views the passes bind (C# `SceneLightingResources`).
pub struct SceneLighting<'a> {
    pub unused: &'a UnusedInputs,
    pub state: &'a LightingResources,
}

/// Binds the scene-lighting code resources and samplers by name: what the deferred-lighting CS and the lit-forward /
/// OIT shaders read. Names a variant doesn't declare are skipped.
pub fn bind_lighting(
    rc: &RenderContext,
    b: &ShaderBindings,
    l: &SceneLighting<'_>,
    sun_shadow_array: &ID3D11ShaderResourceView,
    cull: Option<[&ID3D11ShaderResourceView; 3]>,
) -> Result<()> {
    b.try_set_resource("gCullConstants", l.unused.cull_constants.srv.as_ref())?;
    b.try_set_resource("gLights", l.unused.lights.srv.as_ref())?;
    b.try_set_resource("gProbes", l.unused.probes.srv.as_ref())?;
    b.try_set_resource("gReflectionProbeBlends", l.unused.probe_blends.srv.as_ref())?;
    b.try_set_resource("gSunShadowTree", l.state.sun_shadow_tree.srv.as_ref())?;
    b.try_set_resource("gLightCullResults", cull.map(|c| c[0]))?;
    b.try_set_resource("gProbeCullResults", cull.map(|c| c[1]))?;
    b.try_set_resource("gForwardDecalCullResults", cull.map(|c| c[2]))?;
    b.try_set_resource("gEnvBRDFGeneric", l.state.env_brdf.srv.as_ref())?;
    b.try_set_resource("gProbeXArray", l.state.probe_volumes[0].srv.as_ref())?;
    b.try_set_resource("gProbeYArray", l.state.probe_volumes[1].srv.as_ref())?;
    b.try_set_resource("gProbeZArray", l.state.probe_volumes[2].srv.as_ref())?;
    b.try_set_resource("gCookieArray", l.unused.cookies.srv.as_ref())?;
    b.try_set_resource("gReflectionProbeArray", Some(&l.state.reflection))?;
    b.try_set_resource("gDirSpotShadowmapArray", l.unused.spot.srv.as_ref())?;
    b.try_set_resource("gOmniShadowmapArray", Some(&l.unused.omni_array))?;
    b.try_set_resource("gSunShadowmapArray", Some(sun_shadow_array))?;
    b.try_set_sampler("gTrilinearClampSampler", Some(&rc.states.sampler(code_samplers::TRILINEAR_CLAMP)?))?;
    b.try_set_sampler("gBilinearClampSampler", Some(&rc.states.sampler(code_samplers::BILINEAR_CLAMP)?))?;
    b.try_set_sampler("gCmpBilinearClampSampler", Some(&rc.states.sampler(code_samplers::CMP_BILINEAR_CLAMP)?))?;
    Ok(())
}
