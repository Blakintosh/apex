//! The engine ("code") constant buffers, byte for byte as every cached variant reflects them (C# `CodeBuffers`,
//! `CodeSceneConsts`). Matrices are HLSL `row_major` (ToolsGfx compiles with `PACK_MATRIX_ROW_MAJOR`), stored as rows
//! of a row-vector matrix (`System.Numerics.Matrix4x4`'s memory: `m[row][col]`).

/// A row-vector 4×4 matrix in memory order.
pub type M4 = [[f32; 4]; 4];

pub const IDENTITY: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// Plain old data: `#[repr(C)]`, made only of 4-byte scalars with no padding the compiler adds, so its bytes can be
/// uploaded as they are.
///
/// # Safety
///
/// Implement only for such types.
pub unsafe trait Pod: Copy + 'static {}

/// Fixed names, slots and sizes of the engine buffers (`Material_BuildDefaultConstantBuffer` rejects a variant that
/// disagrees).
pub mod names {
    pub const SCENE: &str = "CodeSceneConstBuffer";
    pub const OBJECT: &str = "CodeObjectConstBuffer";
    pub const BONES: &str = "CodeObjectBonesConstBuffer";
    pub const SSAO: &str = "CodeSSAOConstBuffer";
    pub const POST_FX: &str = "CodePostFxConstBuffer";
    /// Apex's own: the preview's state for shaders written for it (`PreviewConsts`). Not an engine buffer, so APE
    /// binds nothing there and a shader reads zeros.
    pub const PREVIEW: &str = "ApexPreviewConstBuffer";
}

/// `CodeSceneTransforms` (512 B). "off" space = camera-relative world (world − camPos).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneTransforms {
    pub wld_to_cam: M4,
    pub cam_to_off: M4,
    pub off_to_cam: M4,
    pub cam_to_clp: M4,
    pub cam_to_wld: M4,
    pub wld_to_clp: M4,
    pub off_to_clp: M4,
    pub clp_to_cam: M4,
}

/// `SSTLightingConstants` (96 B): the sun-shadow-tree lookup.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SstLightingConstants {
    pub dimension_in_tiles: [f32; 2],
    pub inches_per_texel: f32,
    pub span_in_inches: f32,
    pub off_to_pin_transform: M4,
    pub coord_scale: f32,
    pub root_offset: u32,
    pub pad: [u32; 2],
}

/// `CoreSunConstants` (256 B, cb9 @736).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SunConstants {
    /// Unit vector pointing *to* the sun.
    pub wld_dir: [f32; 3],
    pub split_depth_offset: f32,
    pub color: [f32; 3],
    pub spec_scale: f32,
    pub global_probe_exposure: f32,
    pub avg_global_probe_color: [f32; 3],
    pub split_pin_transform: [[f32; 4]; 3],
    pub sun_cookie_index: u32,
    pub sun_cookie_intensity: f32,
    pub sun_volumetric_cookie_intensity: f32,
    pub tools_gfx_disable_sun_shadow: u32,
    pub sun_cookie_transform: [[f32; 4]; 2],
    pub intensity: f32,
    pub split_array_offset: i32,
    pub pad0: [f32; 2],
    pub sst: SstLightingConstants,
}

/// `CoreWeatherConsts` (80 B).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeatherConsts {
    pub rain: f32,
    pub wind_speed: f32,
    pub wind_dir_sin: f32,
    pub wind_dir_cos: f32,
    pub weather_tile: f32,
    pub weather_vector: [f32; 3],
    pub weather_vector2: [f32; 3],
    pub pad0: f32,
    pub weather_tint: [f32; 3],
    pub pad1: f32,
    pub weather_tint2: [f32; 3],
    pub pad2: f32,
}

/// `CodeSceneConsts`, cbuffer `CodeSceneConstBuffer` at b9 (1552 B).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneConsts {
    pub transforms: SceneTransforms,
    /// `CoreFogConstants` (224 B): the preview sets only the two colours; the rest is stale memory in APE (NaN/1e±30
    /// in captures), so no preview shader may depend on it.
    pub fog_color: [f32; 4],
    pub sun_fog_color: [f32; 4],
    pub fog_rest: [u32; 48],
    pub sun: SunConstants,
    /// `CoreGlobalProbePack`: f32[0..2] = the global probe's origin relative to the camera.
    pub global_probe: [u32; 12],
    pub weather: WeatherConsts,
    pub tri_density_flags: [u32; 4],
    pub tri_density_params: [f32; 4],
    pub outdoor_occlusion_tree: SstLightingConstants,
    pub outdoor_pin_to_world_z: [f32; 4],
    pub shader_debug: [f32; 20],
    pub shader_debug_toggles: [u32; 4],
    pub wld_camera_position: [f32; 3],
    pub pad0: f32,
    pub view_space_scale_bias: [f32; 4],
    pub render_target_width: u32,
    pub render_target_height: u32,
    pub render_target_inv_size: [f32; 2],
    pub near_clip: f32,
    pub far_clip_scale: f32,
    pub time: f32,
    pub siege_time: f32,
    pub exposure: f32,
    pub inv_exposure: f32,
    pub exposure_clamped: f32,
    pub pad1: f32,
    pub num_lights: u32,
    pub num_probes: u32,
    pub num_shadowed_lights: u32,
    pub num_override_probes: u32,
    pub lighting_mode: u32,
    pub num_lit_fog_volumes: u32,
    pub num_compute_sprites: u32,
    pub pad2: u32,
    pub spot_shadow_resolution_and_rcp: [f32; 2],
    pub compute_sprites_debug: u32,
    pub num_compute_lmaps: u32,
    pub sky_rotation: [f32; 2],
    pub sky_size: f32,
    pub sky_transition: f32,
    pub force_view_to_normal: u32,
    pub num_forward_decals: u32,
    pub num_attenuation_volumes: u32,
    pub full_hdr: u32,
    pub extra_clip_plane0: [f32; 4],
    pub extra_clip_plane1: [f32; 4],
}

impl Default for SceneConsts {
    fn default() -> Self {
        SceneConsts {
            transforms: SceneTransforms::default(),
            fog_color: [0.0; 4],
            sun_fog_color: [0.0; 4],
            fog_rest: [0; 48],
            sun: SunConstants::default(),
            global_probe: [0; 12],
            weather: WeatherConsts::default(),
            tri_density_flags: [0; 4],
            tri_density_params: [0.0; 4],
            outdoor_occlusion_tree: SstLightingConstants::default(),
            outdoor_pin_to_world_z: [0.0; 4],
            shader_debug: [0.0; 20],
            shader_debug_toggles: [0; 4],
            wld_camera_position: [0.0; 3],
            pad0: 0.0,
            view_space_scale_bias: [0.0; 4],
            render_target_width: 0,
            render_target_height: 0,
            render_target_inv_size: [0.0; 2],
            near_clip: 0.0,
            far_clip_scale: 0.0,
            time: 0.0,
            siege_time: 0.0,
            exposure: 0.0,
            inv_exposure: 0.0,
            exposure_clamped: 0.0,
            pad1: 0.0,
            num_lights: 0,
            num_probes: 0,
            num_shadowed_lights: 0,
            num_override_probes: 0,
            lighting_mode: 0,
            num_lit_fog_volumes: 0,
            num_compute_sprites: 0,
            pad2: 0,
            spot_shadow_resolution_and_rcp: [0.0; 2],
            compute_sprites_debug: 0,
            num_compute_lmaps: 0,
            sky_rotation: [0.0; 2],
            sky_size: 0.0,
            sky_transition: 0.0,
            force_view_to_normal: 0,
            num_forward_decals: 0,
            num_attenuation_volumes: 0,
            full_hdr: 0,
            extra_clip_plane0: [0.0; 4],
            extra_clip_plane1: [0.0; 4],
        }
    }
}

/// `lightingMode`: full deferred lighting (the preview's "Lighting" on).
pub const LIGHTING_MODE_REAL: u32 = 3;

/// `CodeObjectConsts`, cbuffer b10 (208 B); also the element of `gObjectInstanceData` (t30).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectConsts {
    pub world_matrix: M4,
    pub custom_float4s: [[f32; 4]; 7],
    pub custom_ints: [i32; 4],
    pub has_bones: u32,
    pub has_siege_anim: u32,
    pub siege_anim_offset: f32,
    pub sort_depth: f32,
}

impl ObjectConsts {
    pub const IDENTITY: ObjectConsts = ObjectConsts {
        world_matrix: IDENTITY,
        custom_float4s: [[0.0; 4]; 7],
        custom_ints: [0; 4],
        has_bones: 0,
        has_siege_anim: 0,
        siege_anim_offset: 0.0,
        sort_depth: 0.0,
    };

    /// cb10 as the post-FX and compute passes see it: identity world and `customInt4s = (0, passThroughCurve,
    /// linearDebug, useLUT ? 0 : 1)`, (0,0,0,1) in the preview.
    pub fn for_post_fx() -> ObjectConsts {
        let mut c = ObjectConsts::IDENTITY;
        c.custom_ints = [0, 0, 0, 1];
        c
    }
}

impl Default for ObjectConsts {
    fn default() -> Self {
        ObjectConsts::IDENTITY
    }
}

/// `CodeObjectBonesConstBuffer` b11: 1024 bones × 64 B.
pub const BONES_SIZE: usize = 1024 * 64;

/// `CodeSSAOConsts` / `CodeHemiAOConsts`, b12 (160 B).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SsaoConsts {
    pub inv_source_dimension: [f32; 2],
    pub z_clear: f32,
    pub pad0: f32,
    pub inv_thickness_table: [f32; 12],
    pub sample_weight_table: [f32; 12],
    pub inv_slice_dimension: [f32; 2],
    pub reject_fadeoff: f32,
    pub insensitivity: f32,
    pub inv_low_resolution: [f32; 2],
    pub inv_high_resolution: [f32; 2],
    pub noise_filter_strength: f32,
    pub step_size: f32,
    pub blur_tolerance: f32,
    pub upsample_tolerance: f32,
}

/// `CodePostFxConsts`, b13 (704 B): 44 float4 registers.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostFxConsts {
    pub registers: [[f32; 4]; 44],
}

impl PostFxConsts {
    /// `Gfx_DefaultPostFxConsts` (0x140366be0), what the preview uploads: everything 0 but the colour block.
    pub fn preview_defaults() -> PostFxConsts {
        let mut r = [[0.0f32; 4]; 44];
        r[29] = [0.2126, 0.7152, 0.0722, 0.0]; // colorLumaM @464
        r[30] = [-1.0, 1.0, 2.0, -2.0]; // colorRangeM
        r[31] = [1.0, 0.0, 0.0, 2.0]; // colorRangeA
        r[41] = [1.0, 0.0, 0.0, 1.0]; // colorMixR @656
        r[42] = [0.0, 1.0, 0.0, 1.0];
        r[43] = [0.0, 0.0, 0.0, 1.0];
        PostFxConsts { registers: r }
    }
}

/// `ApexPreviewConstBuffer` (16 B): what the preview is doing that the engine would tell a shader some other way.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviewConsts {
    /// The ADS fraction, 0 (hip) to 1: the preview's "Aim down sights", or the recoil preview's. A scope lens reads it
    /// where the game reads `adsZScale`.
    pub aim_down_sights: f32,
    /// 1 in every frame Apex draws (`apexPreview.y`): a shader that shows something only a compile would otherwise
    /// (a height decal's height, `blak_gbuffer_tess_decal_conform.hlsl`) shows it here. Radiant never binds b12.
    pub in_preview: f32,
    pub pad: [f32; 2],
}

// SAFETY: each is `#[repr(C)]` and made only of f32, u32 and i32 (and arrays and structs of them) laid out with no
// implicit padding; the layout asserts below pin every size and the offsets that were checked against captures.
unsafe impl Pod for SceneConsts {}
// SAFETY: as above.
unsafe impl Pod for ObjectConsts {}
// SAFETY: as above.
unsafe impl Pod for SsaoConsts {}
// SAFETY: as above.
unsafe impl Pod for PostFxConsts {}
// SAFETY: as above.
unsafe impl Pod for PreviewConsts {}
// SAFETY: as above.
unsafe impl Pod for f32 {}
// SAFETY: as above.
unsafe impl Pod for u16 {}
// SAFETY: as above.
unsafe impl Pod for u32 {}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<SceneTransforms>() == 512);
    assert!(size_of::<SstLightingConstants>() == 96);
    assert!(size_of::<SunConstants>() == 256);
    assert!(size_of::<WeatherConsts>() == 80);
    assert!(size_of::<SceneConsts>() == 1552);
    assert!(offset_of!(SceneConsts, sun) == 736);
    assert!(offset_of!(SceneConsts, global_probe) == 992);
    assert!(offset_of!(SceneConsts, weather) == 1040);
    assert!(offset_of!(SceneConsts, tri_density_flags) == 1120);
    assert!(offset_of!(SceneConsts, outdoor_occlusion_tree) == 1152);
    assert!(offset_of!(SceneConsts, outdoor_pin_to_world_z) == 1248);
    assert!(offset_of!(SceneConsts, shader_debug) == 1264);
    assert!(offset_of!(SceneConsts, wld_camera_position) == 1360);
    assert!(offset_of!(SceneConsts, view_space_scale_bias) == 1376);
    assert!(offset_of!(SceneConsts, render_target_width) == 1392);
    assert!(offset_of!(SceneConsts, near_clip) == 1408);
    assert!(offset_of!(SceneConsts, time) == 1416);
    assert!(offset_of!(SceneConsts, exposure) == 1424);
    assert!(offset_of!(SceneConsts, num_lights) == 1440);
    assert!(offset_of!(SceneConsts, lighting_mode) == 1456);
    assert!(offset_of!(SceneConsts, spot_shadow_resolution_and_rcp) == 1472);
    assert!(offset_of!(SceneConsts, sky_rotation) == 1488);
    assert!(offset_of!(SceneConsts, force_view_to_normal) == 1504);
    assert!(offset_of!(SceneConsts, extra_clip_plane0) == 1520);
    assert!(offset_of!(SunConstants, split_pin_transform) == 48);
    assert!(offset_of!(SunConstants, sun_cookie_transform) == 112);
    assert!(offset_of!(SunConstants, intensity) == 144);
    assert!(offset_of!(SunConstants, sst) == 160);
    assert!(size_of::<ObjectConsts>() == 208);
    assert!(offset_of!(ObjectConsts, custom_ints) == 176);
    assert!(offset_of!(ObjectConsts, sort_depth) == 204);
    assert!(size_of::<SsaoConsts>() == 160);
    assert!(offset_of!(SsaoConsts, inv_thickness_table) == 16);
    assert!(offset_of!(SsaoConsts, sample_weight_table) == 64);
    assert!(offset_of!(SsaoConsts, inv_slice_dimension) == 112);
    assert!(offset_of!(SsaoConsts, inv_low_resolution) == 128);
    assert!(size_of::<PostFxConsts>() == 704);
};

/// The register and component of cb9 `time` (for `reads_constant`).
pub const SCENE_TIME_OFFSET: usize = std::mem::offset_of!(SceneConsts, time);
