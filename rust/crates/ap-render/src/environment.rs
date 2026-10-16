//! Everything about APE's preview scene that depends on neither the asset nor the device (C# `PreviewEnvironment`):
//! the four lighting states (assetviewer.led + the SSI assets), `$env_brdf_generic`, and each state's SSI skybox model
//! prepared on the CPU. Thread-safe; one per install, shared by every preview.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::{Context as _, Result, bail};
use ap_render_data::assets::CachedImage;
use ap_render_data::lighting::{LightingStates, PreviewLightState, PreviewLighting};

use crate::assets::{ModelOptions, PreparedModel, prepare_model};
use crate::data::RenderData;
use crate::passes::Technique;
use crate::scene::{GlobalProbeInputs, LightingPreset, PreviewCamera, SceneConstantsBuilder, SunShadowParameters};

/// A state's sky: the prepared model, or why there's none (the clear colour shows behind the model then).
pub type Sky = std::result::Result<Arc<PreparedModel>, String>;

pub struct Environment {
    pub data: Arc<RenderData>,
    pub lighting: LightingStates,
    pub env_brdf: Arc<CachedImage>,
    skies: Mutex<HashMap<usize, Arc<OnceLock<Sky>>>>,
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
        Ok(Environment { data, lighting, env_brdf, skies: Mutex::new(HashMap::new()) })
    }

    /// `state`, or the first state when the LED hasn't got it (AP-RND-21).
    pub fn state(&self, state: PreviewLightState) -> &PreviewLighting {
        self.lighting.get(state).unwrap_or(&self.lighting.states[0])
    }

    pub fn has_state(&self, state: PreviewLightState) -> bool {
        self.lighting.get(state).is_some()
    }

    fn sky_cell(&self, state: PreviewLightState) -> Arc<OnceLock<Sky>> {
        self.skies.lock().unwrap_or_else(PoisonError::into_inner).entry(state as usize).or_default().clone()
    }

    /// The state's SSI skybox for RENDER_STAGE_EMISSIVE_SKY, prepared on first call (blocking; cached).
    pub fn sky(&self, state: PreviewLightState) -> Sky {
        self.sky_cell(state).get_or_init(|| self.load_sky(state)).clone()
    }

    /// The sky when it has been prepared, without waiting.
    pub fn sky_if_loaded(&self, state: PreviewLightState) -> Option<Sky> {
        self.sky_cell(state).get().cloned()
    }

    fn load_sky(&self, state: PreviewLightState) -> Sky {
        let name = self.state(state).sun.as_ref().map(|s| s.skybox_model.clone()).unwrap_or_default();
        if name.is_empty() {
            return Err("no skybox model in the SSI".into());
        }
        let options = ModelOptions { techniques: Some(vec![Technique::Emissive]), sort_depth: 1.0, ..ModelOptions::default() };
        prepare_model(&self.data, &name, &options).map(Arc::new).map_err(|e| format!("skybox {name}: {e:#}"))
    }

    /// A cb9 builder for a state at a camera (everything but the camera, size and sun overrides comes from the LED/SSI).
    pub fn scene_builder(&self, state: PreviewLightState, camera: PreviewCamera, width: u32, height: u32) -> Result<SceneConstantsBuilder> {
        let pl = self.state(state);
        let preset = LightingPreset::from_data(pl).with_context(|| format!("SSI '{}' was not found; no sun parameters", pl.ssi_name))?;
        let mut b = SceneConstantsBuilder::new(camera, width, height, preset);
        b.global_probe = Some(GlobalProbeInputs::from_data(pl));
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
