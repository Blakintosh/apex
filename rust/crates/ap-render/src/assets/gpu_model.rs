//! A prepared model on the GPU (C# `PreviewModel`, `PreviewModelLoader.Create`, `XModelLod`): one vertex/index buffer
//! per LOD, an item per surface with the techniques its material draws, and APE's LOD choice per frame.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use ap_render_data::assets::GpuMesh;
use ap_render_data::assets::math::Vec3;

use super::material::{DeviceImages, MaterialFactory};
use super::prepare::{MaterialPasses, PreparedModel};
use crate::constants::{ObjectConsts, SceneConsts};
use crate::data::RenderData;
use crate::gpu::GpuBuffer;
use crate::passes::draw::INDEX_FORMAT;
use crate::passes::{DrawItem, DrawRange, MeshGeometry, PassSet, RenderContext, Technique};
use crate::shaders::{GENERIC_STRIDE, VertexDecl};

/// `lod[i] = G0 · T0 / Ti`: G0 = the geometric mean of LOD0's triangle areas (each ≥ 1e-4), T = triangles.
pub fn lod_metrics(lods: &[GpuMesh]) -> Vec<f32> {
    let Some(lod0) = lods.first() else { return Vec::new() };
    let mut acc = 0f64;
    let mut n = 0u64;
    for s in &lod0.surfaces {
        for t in 0..s.triangle_count {
            let p = |k: usize| s.vertices[s.indices[t * 3 + k] as usize].position;
            let (a, b, c) = (p(0), p(1), p(2));
            let mut area = (c - a).cross(b - a).length() * 0.5;
            // 0.000099999997, as the binary stores it.
            let floor = f32::from_bits(0x38D1_B717);
            if area < floor {
                area = floor;
            }
            acc += f64::from(area).ln();
            n += 1;
        }
    }
    let g0 = if n == 0 { 0.0 } else { (acc / n as f64).exp() as f32 };
    let tris = |m: &GpuMesh| m.surfaces.iter().map(|s| s.triangle_count).sum::<usize>();
    let t0 = tris(lod0) as f32;
    lods.iter().map(|m| g0 * t0 / tris(m).max(1) as f32).collect()
}

/// `X = camToClp._11 · camToClp._22 · (W >> 1) · (H >> 1)` for the view's target size.
pub fn view_scale(cam_to_clp: &crate::constants::M4, width: u32, height: u32) -> f32 {
    cam_to_clp[0][0] * cam_to_clp[1][1] * (width >> 1) as f32 * (height >> 1) as f32
}

/// An orthographic (sun) view: −1 when culled (`radius·P < 1`), else the leading LODs with `√(scale·lod)·P ≤ 1`,
/// clamped to the last. `P = √X`.
pub fn shadow_lod(metrics: &[f32], radius: f32, scene: &SceneConsts) -> i32 {
    let p = view_scale(&scene.transforms.cam_to_clp, scene.render_target_width, scene.render_target_height).sqrt();
    if radius * p < 1.0 {
        return -1;
    }
    let mut lod = 0;
    while lod < metrics.len() && (1.0 * metrics[lod]).sqrt() * p <= 1.0 {
        lod += 1;
    }
    lod.min(metrics.len().saturating_sub(1)) as i32
}

/// The main (perspective) view: `d = |camPos − centre| − radius`; LOD 0 when d ≤ 0, else the leading LODs with
/// `√(scale·lod)·Q ≤ d`, clamped. `Q = √(X/4 + 1/π)`.
pub fn main_lod(metrics: &[f32], center: Vec3, radius: f32, camera: Vec3, scene: &SceneConsts) -> usize {
    let d = camera.distance(center) - radius;
    if d <= 0.0 {
        return 0;
    }
    let q = (view_scale(&scene.transforms.cam_to_clp, scene.render_target_width, scene.render_target_height) / 4.0 + 1.0 / std::f32::consts::PI).sqrt();
    let mut lod = 0;
    while lod < metrics.len() && (1.0 * metrics[lod]).sqrt() * q <= d {
        lod += 1;
    }
    lod.min(metrics.len().saturating_sub(1))
}

/// One surface of one LOD.
#[derive(Clone)]
pub struct LodItem {
    pub mesh: Rc<MeshGeometry>,
    pub range: DrawRange,
    pub object: ObjectConsts,
    pub passes: Rc<PassSet>,
}

/// Skinning of a model's LODs for a frame.
pub trait LodBones {
    /// The bone buffer of `lod` (`None` = bind pose, `hasBones = 0`).
    fn bones(&mut self, lod: usize) -> Option<Rc<[u8]>>;
}

pub struct GpuModel {
    pub name: String,
    pub lod_items: Vec<Vec<LodItem>>,
    /// (surfaces, triangles) per LOD.
    pub lods: Vec<(usize, usize)>,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub lod_metrics: Vec<f32>,
    pub warnings: Vec<String>,
    /// The LODs the last frame picked: main, and per cascade (−1 culled).
    pub last_selection: Cell<(usize, [i32; 3])>,
}

impl GpuModel {
    pub fn center(&self) -> Vec3 {
        (self.bounds_min + self.bounds_max) * 0.5
    }

    /// |max − min| / 2 over every LOD.
    pub fn radius(&self) -> f32 {
        (self.bounds_max - self.bounds_min).length() * 0.5
    }

    /// GPU buffers and material passes for `prepared` (the render thread).
    pub fn create(rc: &RenderContext, images: &DeviceImages, data: &RenderData, prepared: &PreparedModel) -> Result<GpuModel> {
        let factory = MaterialFactory { rc, images, data };
        let mut obj = ObjectConsts::IDENTITY;
        obj.world_matrix = prepared.options.world;
        obj.sort_depth = prepared.options.sort_depth;
        let hidden: Vec<String> = prepared.options.hidden_materials.iter().map(|m| m.to_lowercase()).collect();
        let mut by_material: HashMap<usize, Rc<PassSet>> = HashMap::new();
        let mut passes_for = |passes: &Arc<MaterialPasses>| -> Result<Rc<PassSet>> {
            let key = Arc::as_ptr(passes) as usize;
            if let Some(p) = by_material.get(&key) {
                return Ok(p.clone());
            }
            let mut set: PassSet = Default::default();
            for (t, p) in passes.iter() {
                set[*t as usize] = Some(Rc::new(factory.create(p)?));
            }
            let set = Rc::new(set);
            by_material.insert(key, set.clone());
            Ok(set)
        };
        let mut lod_items = Vec::new();
        for (lod, mesh) in prepared.lods.iter().enumerate() {
            // One VB + IB per LOD, surfaces back to back; index list 0 only.
            let mut vb = Vec::new();
            let mut ib = Vec::new();
            let mut ranges = Vec::new();
            let (mut base_vertex, mut start_index) = (0i32, 0u32);
            for s in &mesh.surfaces {
                vb.extend_from_slice(&s.vertex_bytes());
                ib.extend(s.indices[..s.indices_per_list()].iter().flat_map(|i| i.to_le_bytes()));
                ranges.push(DrawRange { index_count: s.indices_per_list() as u32, start_index, base_vertex });
                base_vertex += s.vertices.len() as i32;
                start_index += s.indices_per_list() as u32;
            }
            let mut items = Vec::new();
            if !vb.is_empty() && !ib.is_empty() {
                let geometry = Rc::new(MeshGeometry {
                    vertex_buffer: GpuBuffer::vertex(&rc.device, &vb, GENERIC_STRIDE as usize, &format!("{} LOD{lod} VB", prepared.name))?,
                    index_buffer: GpuBuffer::index(&rc.device, &ib, 2, &format!("{} LOD{lod} IB", prepared.name))?,
                    index_format: INDEX_FORMAT,
                    decl: VertexDecl::Generic,
                });
                for (s, range) in mesh.surfaces.iter().zip(ranges) {
                    let material = prepared.surface_material(s);
                    if material.eq_ignore_ascii_case("nodraw") || hidden.contains(&s.material.to_lowercase()) {
                        continue;
                    }
                    let Some(Some(passes)) = prepared.materials.get(&material) else { continue };
                    let set = passes_for(passes)?;
                    if set.iter().any(Option::is_some) {
                        items.push(LodItem { mesh: geometry.clone(), range, object: obj, passes: set });
                    }
                }
            }
            lod_items.push(items);
        }
        let (min, max) = prepared.bounds();
        Ok(GpuModel {
            name: prepared.name.clone(),
            lod_items,
            lods: prepared.lods.iter().map(|m| (m.surfaces.len(), m.surfaces.iter().map(|s| s.triangle_count).sum())).collect(),
            bounds_min: min,
            bounds_max: max,
            lod_metrics: lod_metrics(&prepared.lods),
            warnings: prepared.warnings.clone(),
            last_selection: Cell::new((0, [0; 3])),
        })
    }

    /// The draws of a frame: `main` for the main-view stages and, per cascade, `shadow[c]` (−1 culled). A LOD the pose
    /// skins draws in the main view only, as APE: an animated model casts no sun shadow (the anim captures).
    pub fn select(&self, main: usize, shadow: &[i32], pose: Option<&mut dyn LodBones>, world: Option<&crate::constants::M4>) -> Vec<DrawItem> {
        let mut out = Vec::new();
        let mut pose = pose;
        for (lod, items) in self.lod_items.iter().enumerate() {
            let bones = pose.as_mut().and_then(|p| p.bones(lod));
            let animated = bones.is_some();
            let mut mask = 0u32;
            if !animated {
                for (c, s) in shadow.iter().enumerate() {
                    if *s == lod as i32 {
                        mask |= 1 << c;
                    }
                }
            }
            let is_main = lod == main;
            if !is_main && mask == 0 {
                continue;
            }
            for it in items {
                let mut object = it.object;
                if animated {
                    object.has_bones = 1;
                }
                if let Some(w) = world {
                    object.world_matrix = crate::scene::matrix::mul(&object.world_matrix, w);
                }
                out.push(DrawItem {
                    mesh: it.mesh.clone(),
                    range: it.range,
                    object,
                    bones: bones.clone(),
                    passes: it.passes.clone(),
                    main: is_main,
                    shadow_mask: mask,
                    shadow_ranges: [None; 3],
                });
            }
        }
        out
    }

    /// APE's per-frame LOD choice (main from the camera origin, each cascade from its 1024² ortho) and the draws.
    pub fn select_for_frame(&self, scene: &SceneConsts, shadow_views: Option<&[SceneConsts; 3]>, camera: Vec3, pose: Option<&mut dyn LodBones>) -> Vec<DrawItem> {
        let main = main_lod(&self.lod_metrics, self.center(), self.radius(), camera, scene);
        let mut shadow = [0i32; 3];
        let n = match shadow_views {
            Some(views) => {
                for (s, v) in shadow.iter_mut().zip(views) {
                    *s = shadow_lod(&self.lod_metrics, self.radius(), v);
                }
                3
            }
            None => 0,
        };
        self.last_selection.set((main, shadow));
        self.select(main, &shadow[..n], pose, None)
    }

    /// Whether any material reads cb9 `time`.
    pub fn reads_scene_time(&self) -> bool {
        self.lod_items.iter().flatten().any(|i| i.passes.iter().flatten().any(|p| p.reads_scene_time))
    }

    /// Whether any of its draws has `technique`.
    pub fn has(&self, technique: Technique) -> bool {
        self.lod_items.iter().flatten().any(|i| i.passes[technique as usize].is_some())
    }
}
