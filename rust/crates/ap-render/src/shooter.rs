//! Offscreen frames of a prepared model with real D3D11 and APE's shaders (C# Apex.Shots' `OffscreenShooter`): for
//! thumbnails, verification against the C# renderer, and tests. Everything loads synchronously, so the first frame is
//! final.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ap_render_data::lighting::PreviewLightState;
use viewport::{Gpu, GpuOptions, Image, Renderer, render_offscreen};

use crate::assets::PreparedModel;
use crate::environment::{Environment, Light};
use crate::renderer::PreviewRenderer;
use crate::scene::PreviewCamera;

pub struct Shooter {
    gpu: Gpu,
    pub renderer: PreviewRenderer,
}

impl Shooter {
    /// A shooter on its own device (hardware, else WARP).
    pub fn new(env: Arc<Environment>) -> Result<Shooter> {
        let gpu = Gpu::create(GpuOptions { allow_warp_fallback: true, ..GpuOptions::default() })?;
        Shooter::on(gpu, env)
    }

    pub fn on(gpu: Gpu, env: Arc<Environment>) -> Result<Shooter> {
        let mut renderer = PreviewRenderer::new(env);
        renderer.light = Light::Preset(PreviewLightState::Morning);
        renderer.time_override = Some(Duration::ZERO);
        renderer.device_created(&gpu)?;
        Ok(Shooter { gpu, renderer })
    }

    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// One frame of `model` from `camera` at `size`² pixels.
    pub fn shoot(&mut self, model: Option<Arc<PreparedModel>>, camera: PreviewCamera, size: u32) -> Result<Image> {
        self.renderer.model = model;
        self.renderer.camera = camera;
        render_offscreen(&self.gpu, &mut self.renderer, (size, size), 1.0, Duration::ZERO)
    }

    /// The C# shooter's material camera: (−50, 0, 10), 10° down.
    pub fn sphere_camera() -> PreviewCamera {
        PreviewCamera::new([-50.0, 0.0, 10.0], 10.0, 0.0)
    }

    /// A three-quarter view of a model (the C# `ThreeQuarter`).
    pub fn three_quarter(model: &PreparedModel) -> PreviewCamera {
        let (min, max) = model.bounds();
        let c = [(min.x + max.x) * 0.5, (min.y + max.y) * 0.5, (min.z + max.z) * 0.5];
        let r = (max - min).length() * 0.5;
        PreviewCamera::look_at([c[0] + 1.4 * r, c[1] - 1.3 * r, c[2] + 0.6 * r], c)
    }
}

impl Drop for Shooter {
    fn drop(&mut self) {
        self.renderer.device_destroyed();
    }
}
