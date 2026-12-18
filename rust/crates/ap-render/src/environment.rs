//! Everything about APE's preview scene that depends on neither the asset nor the device (C# `PreviewEnvironment`):
//! the four lighting states (assetviewer.led + the SSI assets), `$env_brdf_generic`, each sky's SSI skybox model
//! prepared on the CPU, and (new in the port) any other SSI with its sky's probe baked on the fly ([`crate::bake`]).
//! Thread-safe; one per install, shared by every preview.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{Context as _, Result, bail};
use ap_render_data::assets::CachedImage;
use ap_render_data::assets::gdt::GdtLookup as _;
use ap_render_data::lighting::{LedProbeState, LightingStates, PreviewLightState, PreviewLighting, SunParameters};

use crate::assets::{ModelOptions, PreparedModel, prepare_model};
use crate::data::RenderData;
use crate::passes::Technique;
use crate::scene::{GlobalProbeInputs, LightingPreset, PreviewCamera, SceneConstantsBuilder, SunShadowParameters};

/// A sky's model: prepared, or why there's none (the clear colour shows behind the model then).
pub type Sky = std::result::Result<Arc<PreparedModel>, String>;

/// A baked probe, or why the bake failed.
pub type Bake = std::result::Result<Arc<LedProbeState>, String>;

/// What lights the preview: one of APE's four LED states, or an SSI asset (its sun and sky, its probe baked).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Light {
    Preset(PreviewLightState),
    Ssi(String),
}

impl Default for Light {
    fn default() -> Self {
        Light::Preset(PreviewLightState::Morning)
    }
}

/// The preset whose probe an SSI uses until its own bake is ready, and whose sun shadow tree and probe box it keeps.
const SSI_BASE: PreviewLightState = PreviewLightState::Day;

pub struct Environment {
    pub data: Arc<RenderData>,
    pub lighting: LightingStates,
    pub env_brdf: Arc<CachedImage>,
    /// By skybox model name.
    skies: Mutex<HashMap<String, Arc<OnceLock<Sky>>>>,
    /// By SSI name (folded).
    bakes: Mutex<HashMap<String, Arc<OnceLock<Bake>>>>,
}

impl Environment {
    /// Reads the LED lighting states and the env BRDF (a few hundred ms: off the UI thread). Fails when the install
    /// lacks them.
    pub fn load(data: Arc<RenderData>) -> Result<Environment> {
        let root = &data.install.root;
        let lighting = LightingStates::load(&LightingStates::led_path(root), Some(&LightingStates::ssi_gdt_path(root)), Some(&data.gdt))
            .context("assetviewer.led")?;
        if lighting.states.is_empty() {
            bail!("assetviewer.led has no lighting states");
        }
        let env_brdf = Arc::new(data.env_brdf()?);
        Ok(Environment { data, lighting, env_brdf, skies: Mutex::new(HashMap::new()), bakes: Mutex::new(HashMap::new()) })
    }

    /// `state`, or the first state when the LED hasn't got it (AP-RND-21).
    pub fn state(&self, state: PreviewLightState) -> &PreviewLighting {
        self.lighting.get(state).unwrap_or(&self.lighting.states[0])
    }

    pub fn has_state(&self, state: PreviewLightState) -> bool {
        self.lighting.get(state).is_some()
    }

    /// What `light` lights with: a preset as the LED has it; an SSI with its own sun and sky, and its baked probe once
    /// [`Environment::bake`] has made it (the base preset's until then). An SSI whose bake failed (its sky can't be
    /// drawn) lights as the base preset, sky and all.
    pub fn lighting(&self, light: &Light) -> PreviewLighting {
        match light {
            Light::Preset(s) => self.state(*s).clone(),
            Light::Ssi(name) => match self.baked(name) {
                Some(Err(_)) => self.state(SSI_BASE).clone(),
                bake => {
                    let sun = self.data.gdt.find_typed(name, "ssi").map(|e| SunParameters::from_gdt(name, &e.fields));
                    self.state(SSI_BASE).with_ssi(name, sun, bake.and_then(Result::ok))
                }
            },
        }
    }

    /// Why `light` isn't lit as chosen (its SSI's bake failed).
    pub fn light_error(&self, light: &Light) -> Option<String> {
        match light {
            Light::Ssi(name) => self.baked(name).and_then(Result::err),
            Light::Preset(_) => None,
        }
    }

    /// Whether `light` is lit as it finally will be (a preset, or an SSI whose bake is done or failed).
    pub fn is_final(&self, light: &Light) -> bool {
        match light {
            Light::Preset(_) => true,
            Light::Ssi(name) => self.baked(name).is_some(),
        }
    }

    fn bake_cell(&self, name: &str) -> Arc<OnceLock<Bake>> {
        self.bakes.lock().unwrap_or_else(PoisonError::into_inner).entry(name.to_lowercase()).or_default().clone()
    }

    /// An SSI's baked probe when its bake has finished, without waiting.
    pub fn baked(&self, name: &str) -> Option<Bake> {
        self.bake_cell(name).get().cloned()
    }

    /// Bakes an SSI's probe on a device of its own (blocking, about a second; cached).
    pub fn bake(self: &Arc<Self>, name: &str) -> Bake {
        self.bake_cell(name)
            .get_or_init(|| crate::bake::bake_sky(self.clone(), &Light::Ssi(name.to_owned())).map(Arc::new).map_err(|e| format!("baking {name}'s light: {e:#}")))
            .clone()
    }

    /// The skybox model `light` draws (empty when its SSI names none).
    pub fn sky_model(&self, light: &Light) -> String {
        match light {
            Light::Preset(s) => self.state(*s).sun.as_ref().map(|s| s.skybox_model.clone()).unwrap_or_default(),
            Light::Ssi(_) => self.lighting(light).sun.map(|s| s.skybox_model).unwrap_or_default(),
        }
    }

    fn sky_cell(&self, model: &str) -> Arc<OnceLock<Sky>> {
        self.skies.lock().unwrap_or_else(PoisonError::into_inner).entry(model.to_lowercase()).or_default().clone()
    }

    /// The light's SSI skybox for RENDER_STAGE_EMISSIVE_SKY, prepared on first call (blocking; cached).
    pub fn sky(&self, light: &Light) -> Sky {
        let model = self.sky_model(light);
        self.sky_cell(&model).get_or_init(|| self.load_sky(&model)).clone()
    }

    /// The sky when it has been prepared, without waiting.
    pub fn sky_if_loaded(&self, light: &Light) -> Option<Sky> {
        self.sky_cell(&self.sky_model(light)).get().cloned()
    }

    fn load_sky(&self, name: &str) -> Sky {
        if name.is_empty() {
            return Err("no skybox model in the SSI".into());
        }
        let options = ModelOptions { techniques: Some(vec![Technique::Emissive]), sort_depth: 1.0, ..ModelOptions::default() };
        prepare_model(&self.data, name, &options).map(Arc::new).map_err(|e| format!("skybox {name}: {e:#}"))
    }

    /// A cb9 builder for a light at a camera (everything but the camera, size and sun overrides comes from the
    /// LED/SSI).
    pub fn scene_builder(&self, light: &Light, camera: PreviewCamera, width: u32, height: u32) -> Result<SceneConstantsBuilder> {
        let pl = self.lighting(light);
        let preset = LightingPreset::from_data(&pl).with_context(|| format!("SSI '{}' was not found; no sun parameters", pl.ssi_name))?;
        let mut b = SceneConstantsBuilder::new(camera, width, height, preset);
        b.global_probe = Some(GlobalProbeInputs::from_data(&pl));
        b.sun_shadow = pl.sun.as_ref().map(|sun| {
            let dims = pl.sun_shadow_tree_dimension_in_tiles();
            SunShadowParameters {
                penumbra_inches: sun.penumbra_inches,
                split_distance: self.lighting.led.volumes.first().map_or(3000.0, |v| v.shadow_split_distance),
                sst_dimension_in_tiles: [dims.x, dims.y],
            }
        });
        Ok(b)
    }
}
