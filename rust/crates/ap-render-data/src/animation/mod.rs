//! Animation (C# `Apex.Render.Data.Animation`): clips sampled at a time, bound to a skeleton by bone name, blended, and
//! turned into the b11 bone buffer the vertex shader skins with. The arithmetic follows APE's own (`com_math`) operation
//! for operation, so a pose here matches the C# one, and APE's, to the float.

pub mod blend;
pub mod clip;
pub mod clock;
pub mod mat;
pub mod rig;
pub mod skeleton;
pub mod world_clip;
pub mod xanim_clip;

pub use blend::AnimBlendClip;
pub use clip::{AnimClip, AnimPose, frame_pair, write_skin};
pub use clock::AnimClock;
pub use mat::{AnimMat, AnimMath, AnimMatrix43};
pub use rig::{AnimRig, AnimRigMember};
pub use skeleton::{AnimBoneLayout, AnimSkeleton};
pub use world_clip::{WorldSpaceClip, WorldSpaceFrame, WorldSpaceRoot};
pub use xanim_clip::{XAnimClip, XAnimType};
