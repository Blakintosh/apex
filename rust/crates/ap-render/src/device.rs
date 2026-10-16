//! The device half of the preview shared by every viewport on one device (C# `PreviewDeviceResources`): the render
//! context and the frame's passes, per lighting state the LED textures and the skybox, and the GPU copies of models
//! (shared while used, the three most recently released kept resident so switching back to a tab doesn't re-upload).
//! Made on first use and dropped with the device ([`viewport::Gpu::shared`]), so a device loss takes it all.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use anyhow::Result;
use ap_render_data::lighting::PreviewLightState;
use viewport::Gpu;

use crate::assets::{DeviceImages, GpuModel, PreparedModel};
use crate::environment::Environment;
use crate::passes::lighting::{LightingResources, UnusedInputs};
use crate::passes::{FrameRenderer, RenderContext};

/// Unreferenced models kept on the GPU.
pub const IDLE_MODEL_CAPACITY: usize = 3;

pub struct DeviceResources {
    pub env: Arc<Environment>,
    pub rc: RenderContext,
    pub frame: FrameRenderer,
    pub images: DeviceImages,
    pub unused: UnusedInputs,
    lighting: RefCell<HashMap<usize, Rc<LightingResources>>>,
    skies: RefCell<HashMap<usize, Option<Rc<GpuModel>>>>,
    models: RefCell<Vec<(Weak<PreparedModel>, std::rc::Weak<GpuModel>)>>,
    idle: RefCell<VecDeque<Rc<GpuModel>>>,
}

/// Every environment's resources on one device.
#[derive(Default)]
struct ByEnvironment(RefCell<Vec<(Weak<Environment>, Rc<DeviceResources>)>>);

impl DeviceResources {
    /// The resources of `gpu` for `env`, made on first use.
    pub fn get(gpu: &Gpu, env: &Arc<Environment>) -> Result<Rc<DeviceResources>> {
        let all = gpu.shared(|_| ByEnvironment::default());
        if let Some((_, r)) = all.0.borrow().iter().find(|(w, _)| w.upgrade().is_some_and(|e| Arc::ptr_eq(&e, env))) {
            return Ok(r.clone());
        }
        let rc = RenderContext::new(gpu.device(), gpu.context(), env.data.shaders.clone())?;
        let r = Rc::new(DeviceResources {
            env: env.clone(),
            frame: FrameRenderer::new(&rc)?,
            unused: UnusedInputs::new(gpu.device())?,
            rc,
            images: DeviceImages::default(),
            lighting: RefCell::default(),
            skies: RefCell::default(),
            models: RefCell::default(),
            idle: RefCell::default(),
        });
        let mut list = all.0.borrow_mut();
        list.retain(|(w, _)| w.strong_count() > 0);
        list.push((Arc::downgrade(env), r.clone()));
        Ok(r)
    }

    /// t21–t54 lighting textures of a state.
    pub fn lighting(&self, state: PreviewLightState) -> Result<Rc<LightingResources>> {
        if let Some(l) = self.lighting.borrow().get(&(state as usize)) {
            return Ok(l.clone());
        }
        let l = Rc::new(LightingResources::new(&self.rc.device, self.env.state(state), &self.env.env_brdf)?);
        self.lighting.borrow_mut().insert(state as usize, l.clone());
        Ok(l)
    }

    /// The state's skybox on this device, once its CPU half is ready (`None` while it isn't, or when there is none).
    pub fn sky(&self, state: PreviewLightState) -> Option<Rc<GpuModel>> {
        if let Some(s) = self.skies.borrow().get(&(state as usize)) {
            return s.clone();
        }
        let prepared = self.env.sky_if_loaded(state)?;
        let gpu = prepared.ok().and_then(|p| {
            let m = GpuModel::create(&self.rc, &self.images, &self.env.data, &p).ok().map(Rc::new);
            p.release_image_data();
            m
        });
        self.skies.borrow_mut().insert(state as usize, gpu.clone());
        gpu
    }

    /// The GPU copy of `prepared`: the one already on this device, else made now. Hand it back with
    /// [`DeviceResources::release`] when done with it.
    pub fn acquire(&self, prepared: &Arc<PreparedModel>) -> Result<Rc<GpuModel>> {
        let found = self.models.borrow().iter().find_map(|(p, g)| p.upgrade().filter(|p| Arc::ptr_eq(p, prepared)).and_then(|_| g.upgrade()));
        if let Some(g) = found {
            self.idle.borrow_mut().retain(|i| !Rc::ptr_eq(i, &g));
            return Ok(g);
        }
        let g = Rc::new(GpuModel::create(&self.rc, &self.images, &self.env.data, prepared)?);
        // After the first upload the image data (the bulk of a prepared model) goes; a later device re-reads it.
        prepared.release_image_data();
        let mut models = self.models.borrow_mut();
        models.retain(|(p, g)| p.strong_count() > 0 && g.strong_count() > 0);
        models.push((Arc::downgrade(prepared), Rc::downgrade(&g)));
        Ok(g)
    }

    /// A model no longer drawn: kept resident while it is among the most recently released.
    pub fn release(&self, model: Rc<GpuModel>) {
        let mut idle = self.idle.borrow_mut();
        idle.retain(|i| !Rc::ptr_eq(i, &model));
        idle.push_front(model);
        idle.truncate(IDLE_MODEL_CAPACITY);
    }
}
