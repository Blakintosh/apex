//! cb9 (`CodeSceneConsts`) for the preview, exactly as `Gfx_SetViewParms` / `Gfx_BeginScene` /
//! `ToolsGfx_PreviewRenderFrame` build it (C# `SceneConstantsBuilder`, `LightingPreset`), with the quirks the captures
//! showed: reversed-Z infinite projection with near 1, `farClipScale = −0`, the aspect- and FOV-independent
//! `viewSpaceScaleBias`, and non-zero weather defaults.

use ap_render_data::lighting::PreviewLighting;

use super::cascades::{self, CascadeInputs, SHADOW_FAR_CLIP_SCALE, SHADOW_NEAR_CLIP, SHADOW_TARGET_SIZE, SunShadowSetup};
use super::matrix::V3;
use super::view::{PreviewCamera, build_view, exposure, sky_rotation};
use crate::constants::{LIGHTING_MODE_REAL, SceneConsts, SstLightingConstants};

/// One lighting state's sun and exposure inputs (an assetviewer.led state bound to an SSI asset).
#[derive(Clone, Debug, PartialEq)]
pub struct LightingPreset {
    pub name: String,
    pub ssi_asset: String,
    /// SSI sun pitch and yaw, degrees.
    pub sun_pitch: f32,
    pub sun_yaw: f32,
    /// sRGB → linear SSI sun colour, before intensity.
    pub sun_linear_color: V3,
    /// SSI `stops`: intensity = 2^stops.
    pub sun_stops: f32,
    pub spec_compensation: f32,
    pub ev_min: f32,
    pub ev_max: f32,
    /// LED global probe exposure P.
    pub global_probe_exposure: f32,
    pub avg_global_probe_color: V3,
    pub skybox_model: String,
    pub enable_sun: bool,
}

/// sRGB → linear in float, as `Gfx_LoadSSI`'s helper (0x14026F550): the captured `sun.color` bit for bit.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c > 0.04045 { ((c + 0.055) / 1.055).powf(2.4) } else { c / 12.92 }
}

impl LightingPreset {
    /// From the data layer (an LED state and its SSI). `None` when the SSI wasn't found (no sun parameters).
    pub fn from_data(state: &PreviewLighting) -> Option<LightingPreset> {
        let sun = state.sun.as_ref()?;
        let c = sun.color_srgb;
        let avg = state.average_global_probe_color();
        Some(LightingPreset {
            name: format!("{:?}", state.state),
            ssi_asset: state.ssi_name.clone(),
            sun_pitch: sun.pitch,
            sun_yaw: sun.yaw,
            sun_linear_color: [srgb_to_linear(c.x), srgb_to_linear(c.y), srgb_to_linear(c.z)],
            sun_stops: sun.stops,
            spec_compensation: sun.spec_compensation,
            ev_min: sun.ev_min,
            ev_max: sun.ev_max,
            global_probe_exposure: state.global_probe_exposure(),
            avg_global_probe_color: [avg.x, avg.y, avg.z],
            skybox_model: sun.skybox_model.clone(),
            enable_sun: sun.enable_sun,
        })
    }

    /// `wldDir = (−cosP·cosY, −cosP·sinY, sinP)`: points to the sun.
    pub fn sun_direction(&self) -> V3 {
        let d2r = std::f32::consts::PI / 180.0;
        let (cp, sp) = ((self.sun_pitch * d2r).cos(), (self.sun_pitch * d2r).sin());
        let (cy, sy) = ((self.sun_yaw * d2r).cos(), (self.sun_yaw * d2r).sin());
        [-cp * cy, -cp * sy, sp]
    }

    pub fn sun_intensity(&self) -> f32 {
        2f32.powf(self.sun_stops)
    }

    pub fn sun_color(&self) -> V3 {
        let i = self.sun_intensity();
        [self.sun_linear_color[0] * i, self.sun_linear_color[1] * i, self.sun_linear_color[2] * i]
    }

    pub fn spec_scale(&self) -> f32 {
        2f32.powf(self.spec_compensation).clamp(0.0, 65504.0)
    }
}

/// The LED global probe: its world origin (cb9 stores it camera-relative) and the rest of the 48-byte pack.
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalProbeInputs {
    pub world_origin: V3,
    pub pack_tail: [u32; 9],
}

impl GlobalProbeInputs {
    pub fn from_data(state: &PreviewLighting) -> GlobalProbeInputs {
        let data = state.global_probe_data(ap_render_data::assets::math::Vec3::ZERO);
        let c = state.probe_config.center;
        GlobalProbeInputs { world_origin: [c.x, c.y, c.z], pack_tail: std::array::from_fn(|i| data[3 + i].to_bits()) }
    }
}

/// The inputs of APE's per-frame cascades: SSI penumbra, LED split distance, the state's SST tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunShadowParameters {
    pub penumbra_inches: f32,
    pub split_distance: f32,
    pub sst_dimension_in_tiles: [f32; 2],
}

/// cb9 for one frame.
#[derive(Clone, Debug)]
pub struct SceneConstantsBuilder {
    pub camera: PreviewCamera,
    pub width: u32,
    pub height: u32,
    pub lighting: LightingPreset,
    /// The preview's "Lighting" toggle; false = "No Lighting" (the unlit scene path).
    pub lighting_enabled: bool,
    /// User sun rotation (degrees) replacing the state's.
    pub sun_pitch_override: Option<f32>,
    pub sun_yaw_override: Option<f32>,
    pub sky_rotation_offset: f32,
    pub sky_size: f32,
    pub time: f32,
    /// cb9 `siegeTime`: the playing xanim's seconds.
    pub siege_time: f32,
    pub global_probe: Option<GlobalProbeInputs>,
    pub sun_shadow: Option<SunShadowParameters>,
    /// `gSpotShadowResolutionAndRcp.x` (lighting RT0 is 2048²).
    pub spot_shadow_resolution: f32,
}

impl SceneConstantsBuilder {
    pub fn new(camera: PreviewCamera, width: u32, height: u32, lighting: LightingPreset) -> SceneConstantsBuilder {
        SceneConstantsBuilder {
            camera,
            width,
            height,
            lighting,
            lighting_enabled: true,
            sun_pitch_override: None,
            sun_yaw_override: None,
            sky_rotation_offset: 0.0,
            sky_size: 8000.0,
            time: 0.0,
            siege_time: 0.0,
            global_probe: None,
            sun_shadow: None,
            spot_shadow_resolution: 2048.0,
        }
    }

    /// The lighting with the sun overrides applied.
    fn sun_lighting(&self) -> LightingPreset {
        let mut l = self.lighting.clone();
        if let Some(p) = self.sun_pitch_override {
            l.sun_pitch = p;
        }
        if let Some(y) = self.sun_yaw_override {
            l.sun_yaw = y;
        }
        l
    }

    /// cb9 and the frame's cascades (`None` without a sun or its shadow parameters).
    pub fn build(&self) -> (SceneConsts, Option<SunShadowSetup>) {
        let mut c = SceneConsts::default();
        let pos = self.camera.position;
        let view = build_view(&self.camera, self.width, self.height);
        c.transforms = view.transforms.to_constants();
        // cb9 wldCameraPosition is row 3 of the inverted view (1–2 ulp off the raw origin, which everything else uses).
        c.wld_camera_position = view.transforms.wld_camera_position;
        c.near_clip = view.near_clip;
        c.far_clip_scale = view.far_clip_scale;
        c.view_space_scale_bias = view.view_space_scale_bias;
        c.render_target_width = self.width;
        c.render_target_height = self.height;
        c.render_target_inv_size = [1.0 / self.width as f32, 1.0 / self.height as f32];
        c.time = self.time;
        c.siege_time = self.siege_time;
        // Fog: only the colours are set in the preview.
        c.fog_color = [1.0, 1.0, 1.0, 0.0];
        c.sun_fog_color = [1.0, 1.0, 1.0, 0.0];
        // Weather defaults as captured.
        c.weather.rain = 1.0;
        c.weather.wind_speed = 5.0;
        c.weather.weather_tile = 4.0;
        c.weather.weather_vector = [0.0, 1.0, 0.0];
        c.weather.weather_vector2 = [1.0, 0.0, 0.0];
        c.weather.weather_tint = [1.0, 1.0, 1.0];
        c.weather.weather_tint2 = [1.0, 0.0, 0.0];

        // Sun (Gfx_BuildSunParams / Gfx_BuildCoreSunConstants).
        let lighting = &self.lighting;
        let sun = self.sun_lighting();
        let sun_dir = sun.sun_direction();
        c.sun.wld_dir = sun_dir;
        c.sun.color = sun.sun_color();
        c.sun.intensity = sun.sun_intensity();
        c.sun.spec_scale = sun.spec_scale();
        c.sun.global_probe_exposure = lighting.global_probe_exposure;
        c.sun.avg_global_probe_color = lighting.avg_global_probe_color;
        c.sun.tools_gfx_disable_sun_shadow = u32::from(!lighting.enable_sun);
        let setup = match self.sun_shadow {
            Some(p) if lighting.enable_sun => Some(cascades::compute(
                &view.shadow_camera(),
                &CascadeInputs {
                    sun_direction: sun_dir,
                    penumbra_inches: p.penumbra_inches,
                    split_distance: p.split_distance,
                    sst_dimension_in_tiles: p.sst_dimension_in_tiles,
                },
            )),
            _ => None,
        };
        if let Some(s) = &setup {
            c.sun.split_pin_transform = s.split_pin_transform;
            c.sun.split_depth_offset = s.split_depth_offset;
            c.sun.split_array_offset = s.split_array_offset;
            c.sun.sst = SstLightingConstants {
                dimension_in_tiles: s.sst_dimension_in_tiles,
                inches_per_texel: s.sst_inches_per_texel,
                span_in_inches: s.sst_span_in_inches,
                off_to_pin_transform: s.off_to_pin(pos),
                coord_scale: s.sst_coord_scale,
                root_offset: s.sst_root_offset,
                pad: [0; 2],
            };
        }
        // Global probe, relative to cb9's wldCameraPosition (the view-derived one).
        if let Some(gp) = &self.global_probe {
            let w = c.wld_camera_position;
            let rel = [gp.world_origin[0] - w[0], gp.world_origin[1] - w[1], gp.world_origin[2] - w[2]];
            c.global_probe[0] = rel[0].to_bits();
            c.global_probe[1] = rel[1].to_bits();
            c.global_probe[2] = rel[2].to_bits();
            c.global_probe[3..12].copy_from_slice(&gp.pack_tail);
        }
        // Exposure (ToolsGfx_PreviewRenderFrame @0x140145d5a), single precision as APE.
        let e = exposure(lighting.global_probe_exposure, lighting.ev_min, lighting.ev_max);
        c.exposure = e;
        c.inv_exposure = 1.0 / e;
        c.exposure_clamped = e;
        // Gfx_BeginScene scalars.
        c.lighting_mode = if self.lighting_enabled { LIGHTING_MODE_REAL } else { 0 };
        c.spot_shadow_resolution_and_rcp = [self.spot_shadow_resolution, 1.0 / self.spot_shadow_resolution];
        c.sky_rotation = sky_rotation(sun_dir, self.sky_rotation_offset);
        c.sky_size = self.sky_size;
        c.sky_transition = 0.0;
        c.full_hdr = 0;
        (c, setup)
    }
}

/// The b9 of each cascade draw ("sun shadow dynamics (i)"): the main view's constants with the cascade's transforms
/// and camera, a 1024² target, `nearClip = −0`, `farClipScale = 1/16384`, exposure 1, `lightingMode` 0, and the global
/// probe and weather zeroed. The sun block is byte-identical to the main view's.
pub fn sun_shadow_views(main: &SceneConsts, setup: &SunShadowSetup) -> [SceneConsts; 3] {
    std::array::from_fn(|i| {
        let t = setup.cascades[i].transforms();
        let mut v = *main;
        v.transforms = t.to_constants();
        v.wld_camera_position = t.wld_camera_position;
        v.render_target_width = SHADOW_TARGET_SIZE;
        v.render_target_height = SHADOW_TARGET_SIZE;
        let inv = 1.0 / SHADOW_TARGET_SIZE as f32;
        v.render_target_inv_size = [inv, inv];
        v.near_clip = SHADOW_NEAR_CLIP;
        v.far_clip_scale = SHADOW_FAR_CLIP_SCALE;
        v.exposure = 1.0;
        v.inv_exposure = 1.0;
        v.exposure_clamped = 1.0;
        v.lighting_mode = 0;
        v.global_probe = [0; 12];
        v.weather = Default::default();
        v
    })
}

/// cb9 `time` for a frame drawn `elapsed` seconds after the viewport started: wrapped every three hours, as
/// `ToolsGfx_PreviewRenderFrame` wraps its QueryPerformanceCounter time (so the float keeps its precision).
pub fn scene_time(elapsed: std::time::Duration) -> f32 {
    (elapsed.as_secs_f64() % 10800.0) as f32
}

/// The "2D" b9 (sub_140605B20): the frame's with every transform identity, so a fullscreen quad's clip positions pass
/// through `camToClp` (the SSS blur).
pub fn scene_2d(scene: &SceneConsts) -> SceneConsts {
    let mut s = *scene;
    let i = crate::constants::IDENTITY;
    s.transforms = crate::constants::SceneTransforms {
        wld_to_cam: i,
        cam_to_off: i,
        off_to_cam: i,
        cam_to_clp: i,
        cam_to_wld: i,
        wld_to_clp: i,
        off_to_clp: i,
        clp_to_cam: i,
    };
    s
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The C#'s capture-matched Morning preset.
    pub(crate) fn morning() -> LightingPreset {
        LightingPreset {
            name: "Morning".into(),
            ssi_asset: "default_morning".into(),
            sun_pitch: 165.0,
            sun_yaw: 263.0,
            sun_linear_color: [1.0, 0.775_787_66, 0.508_764_1],
            sun_stops: 11.299_998,
            spec_compensation: 0.0,
            ev_min: -32.0,
            ev_max: 31.0,
            global_probe_exposure: 442.314_85,
            avg_global_probe_color: [0.958_028_5, 1.012_193_3, 1.002_804_5],
            skybox_model: "skybox_default_day_clear_0700".into(),
            enable_sun: true,
        }
    }

    #[test]
    fn ap_rnd_20_scene_time_wraps_every_three_hours() {
        assert_eq!(scene_time(std::time::Duration::from_secs_f64(12.5)), 12.5);
        assert_eq!(scene_time(std::time::Duration::from_secs(3 * 3600 + 2)), 2.0);
    }

    #[test]
    fn ap_rnd_06_cascades_cover_an_eighth_a_half_and_all_of_the_split() {
        let mut b = SceneConstantsBuilder::new(PreviewCamera::default(), 1600, 861, morning());
        b.sun_shadow = Some(SunShadowParameters { penumbra_inches: 4.0, split_distance: 3000.0, sst_dimension_in_tiles: [64.0, 64.0] });
        let (c, setup) = b.build();
        let s = setup.expect("cascades with a sun");
        let d = s.cascades[2].split_distance;
        assert!((s.cascades[0].split_distance - d / 8.0).abs() < 1e-3 && (s.cascades[1].split_distance - d / 2.0).abs() < 1e-3);
        assert_eq!(s.cascades[1].texel_size * 2.0, s.cascades[2].texel_size);
        assert_eq!(c.sun.sst.inches_per_texel, 4.0);
        assert_eq!(s.split_depth_offset % 4095.8125, 0.0);
        let views = sun_shadow_views(&c, &s);
        assert_eq!(views[0].sun, c.sun);
        assert_eq!((views[1].render_target_width, views[1].exposure, views[1].lighting_mode), (1024, 1.0, 0));
    }
}
