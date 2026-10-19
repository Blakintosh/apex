//! The device half of the preview shared by every viewport on one device (C# `PreviewDeviceResources`): the render
//! context and the frame's passes, per lighting state the LED textures and the skybox, and the GPU copies of models
//! (shared while used, the three most recently released kept resident so switching back to a tab doesn't re-upload).
//! Made on first use and dropped with the device ([`viewport::Gpu::shared`]), so a device loss takes it all.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use anyhow::Result;
use viewport::Gpu;

use crate::assets::background::Pending;
use crate::assets::{DeviceImages, GpuModel, PreparedModel};
use crate::renderer::Waker;
use crate::environment::{Environment, Light};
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
    /// By light, and whether it was lit finally (an SSI's provisional lighting is replaced once its bake is done).
    lighting: RefCell<HashMap<(Light, bool), Rc<LightingResources>>>,
    /// By skybox model.
    skies: RefCell<HashMap<String, Option<Rc<GpuModel>>>>,
    models: RefCell<Vec<(Weak<PreparedModel>, std::rc::Weak<GpuModel>)>>,
    idle: RefCell<VecDeque<Rc<GpuModel>>>,
    /// Models being made on workers.
    making: RefCell<Vec<(Arc<PreparedModel>, Pending<GpuModel>)>>,
}

/// What asking for a model's GPU copy without waiting for it gives.
pub enum Acquired {
    Ready(Rc<GpuModel>),
    /// Being made on a worker; the waker is called when it is done.
    Pending,
    Failed(String),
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
            making: RefCell::default(),
        });
        let mut list = all.0.borrow_mut();
        list.retain(|(w, _)| w.strong_count() > 0);
        list.push((Arc::downgrade(env), r.clone()));
        Ok(r)
    }

    /// t21–t54 lighting textures of a light.
    pub fn lighting(&self, light: &Light) -> Result<Rc<LightingResources>> {
        let key = (light.clone(), self.env.is_final(light));
        if let Some(l) = self.lighting.borrow().get(&key) {
            return Ok(l.clone());
        }
        let l = Rc::new(LightingResources::new(&self.rc.device, &self.env.lighting(light), &self.env.env_brdf)?);
        let mut cache = self.lighting.borrow_mut();
        // A provisional SSI lighting goes once its final one is made.
        if key.1 {
            cache.remove(&(light.clone(), false));
        }
        cache.insert(key, l.clone());
        Ok(l)
    }

    /// The light's skybox on this device, once its CPU half is ready (`None` while it isn't, or when there is none).
    pub fn sky(&self, light: &Light) -> Option<Rc<GpuModel>> {
        let model = self.env.sky_model(light).to_lowercase();
        if let Some(s) = self.skies.borrow().get(&model) {
            return s.clone();
        }
        let prepared = self.env.sky_if_loaded(light)?;
        let gpu = prepared.ok().and_then(|p| {
            let m = GpuModel::create(&self.rc, &self.images, &self.env.data, &p).ok().map(Rc::new);
            p.release_image_data();
            m
        });
        self.skies.borrow_mut().insert(model, gpu.clone());
        gpu
    }

    /// The GPU copy of `prepared`: the one already on this device, else made now. Hand it back with
    /// [`DeviceResources::release`] when done with it.
    pub fn acquire(&self, prepared: &Arc<PreparedModel>) -> Result<Rc<GpuModel>> {
        if let Some(g) = self.resident(prepared) {
            return Ok(g);
        }
        let g = Rc::new(GpuModel::create(&self.rc, &self.images, &self.env.data, prepared)?);
        // After the first upload the image data (the bulk of a prepared model) goes; a later device re-reads it.
        prepared.release_image_data();
        self.register(prepared, &g);
        Ok(g)
    }

    /// [`DeviceResources::acquire`] without waiting (AP-RND-36): a model not on this device yet is made on a worker
    /// (device only, never the immediate context) and handed over here when ready; ask again after `wake` is called.
    pub fn acquire_later(&self, prepared: &Arc<PreparedModel>, wake: &Waker) -> Acquired {
        if let Some(g) = self.resident(prepared) {
            return Acquired::Ready(g);
        }
        let mut making = self.making.borrow_mut();
        // A finished copy nobody asks for any more (its model was replaced meanwhile) is dropped.
        making.retain(|(p, job)| !job.is_done() || Arc::strong_count(p) > 1);
        let Some(at) = making.iter().position(|(p, _)| Arc::ptr_eq(p, prepared)) else {
            let (device, data, model) = (self.rc.device.clone(), self.env.data.clone(), prepared.clone());
            let job = Pending::spawn(
                move || {
                    let g = GpuModel::create_detached(&device, &data, &model)?;
                    model.release_image_data();
                    Ok(g)
                },
                Some(wake.clone()),
            );
            making.push((prepared.clone(), job));
            return Acquired::Pending;
        };
        match making[at].1.take() {
            None => Acquired::Pending,
            Some(result) => {
                making.remove(at);
                match result {
                    Ok(g) => {
                        let g = Rc::new(g);
                        self.register(prepared, &g);
                        Acquired::Ready(g)
                    }
                    Err(e) => Acquired::Failed(e),
                }
            }
        }
    }

    /// Whether a model is being made on a worker now.
    pub fn making(&self) -> usize {
        self.making.borrow().iter().filter(|(_, j)| !j.is_done()).count()
    }

    fn resident(&self, prepared: &Arc<PreparedModel>) -> Option<Rc<GpuModel>> {
        let found = self.models.borrow().iter().find_map(|(p, g)| p.upgrade().filter(|p| Arc::ptr_eq(p, prepared)).and_then(|_| g.upgrade()))?;
        self.idle.borrow_mut().retain(|i| !Rc::ptr_eq(i, &found));
        Some(found)
    }

    fn register(&self, prepared: &Arc<PreparedModel>, g: &Rc<GpuModel>) {
        let mut models = self.models.borrow_mut();
        models.retain(|(p, g)| p.strong_count() > 0 && g.strong_count() > 0);
        models.push((Arc::downgrade(prepared), Rc::downgrade(g)));
    }

    /// A model no longer drawn: kept resident while it is among the most recently released.
    pub fn release(&self, model: Rc<GpuModel>) {
        let mut idle = self.idle.borrow_mut();
        idle.retain(|i| !Rc::ptr_eq(i, &model));
        idle.push_front(model);
        idle.truncate(IDLE_MODEL_CAPACITY);
    }
}
