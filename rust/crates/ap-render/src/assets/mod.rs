//! Models, materials and poses: prepared on the CPU from the install's data, made into GPU objects on the device.

pub mod anim;
pub mod background;
pub mod gpu_model;
pub mod kick;
pub mod material;
pub mod pose;
pub mod prepare;
pub mod shapes;

pub use gpu_model::{GpuModel, LodBones, main_lod, shadow_lod};
pub use kick::Kick;
pub use material::{DeviceImages, MaterialFactory, PreparedPass, StandIn, plan_primitive, prepare_pass};
pub use pose::{ClipPose, Overlay, PreviewPose, RigPose};
pub use prepare::{DECAL_UNDERLAY_MATERIAL, DEFAULT_MATERIAL, ModelOptions, PreparedModel, prepare_meshes, prepare_model, prepare_shape};
