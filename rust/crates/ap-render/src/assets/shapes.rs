//! Procedural meshes in the generic vertex layout, for previewing a material on its own (C# `PreviewShapes`).

use ap_render_data::assets::gpu_mesh::{pack_weights, snorm8};
use ap_render_data::assets::math::{Vec2, Vec3};
use ap_render_data::assets::{GenericVertex, GpuMesh, GpuSurface};

/// A UV sphere (Z up, centred on the origin) of one surface drawn with `material`: u wraps once around Z (twice over
/// the texture), v runs top to bottom; tangent and bitangent follow the UVs; white opaque vertex colour.
pub fn sphere(material: &str, radius: f32, segments: u32, rings: u32) -> GpuMesh {
    let mut vertices = Vec::with_capacity(((segments + 1) * (rings + 1)) as usize);
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let theta = v * std::f32::consts::PI; // 0 at the top pole
        let (st, ct) = (theta.sin(), theta.cos());
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * 2.0 * std::f32::consts::PI;
            let (sp, cp) = (phi.sin(), phi.cos());
            let n = Vec3::new(st * cp, st * sp, ct);
            let tangent = Vec3::new(-sp, cp, 0.0);
            let mut bitangent = Vec3::new(ct * cp, ct * sp, -st);
            if st < 1e-4 {
                bitangent = n.cross(tangent);
            }
            let sign = n.cross(tangent).dot(bitangent) >= 0.0;
            vertices.push(GenericVertex {
                position: n * radius,
                color: 0xFFFF_FFFF,
                tex_coord: Vec2::new(u * 2.0, v),
                normal: pack(n, 0),
                tangent: pack(tangent, if sign { 127 } else { -127 }),
                bone_index: [0; 4],
                bone_weights: pack_weights(1.0, 0.0, 0.0, 0.0),
            });
        }
    }
    let stride = segments + 1;
    let mut indices: Vec<u16> = Vec::with_capacity((segments * rings * 6) as usize);
    for r in 0..rings {
        for s in 0..segments {
            let a = r * stride + s;
            let b = a + stride;
            // Clockwise seen from outside (BO3 front faces are CW).
            indices.extend([a, a + 1, b, a + 1, b + 1, b].map(|i| i as u16));
        }
    }
    let surface = GpuSurface {
        material: material.to_owned(),
        triangle_count: indices.len() / 3,
        vertices,
        indices,
        rigid_bone: 0,
        bounds_min: Vec3::splat(-radius),
        bounds_max: Vec3::splat(radius),
    };
    GpuMesh {
        bounds_min: surface.bounds_min,
        bounds_max: surface.bounds_max,
        surfaces: vec![surface],
        bones: Vec::new(),
        bind_pose: Vec::new(),
        local_bones: Vec::new(),
        base_mats: Vec::new(),
        bone_bounds: Vec::new(),
    }
}

/// What a material is previewed on: APE's Shape menu, in its order. Every shape but the sphere is one of APE's
/// `ape_preview_*` xmodels (`model_export\code.gdt`), drawn with the material on every surface; the sphere is
/// [`preview_sphere`], which needs no cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreviewShape {
    #[default]
    Sphere,
    Cube,
    Plane,
    FxAnimPlane,
    Cylinder,
    CubeReveal,
    CubeRevealDark,
    PlaneReveal,
    PlaneRevealDark,
    Monkey,
}

impl PreviewShape {
    pub const ALL: [PreviewShape; 10] = [
        PreviewShape::Sphere,
        PreviewShape::Cube,
        PreviewShape::Plane,
        PreviewShape::FxAnimPlane,
        PreviewShape::Cylinder,
        PreviewShape::CubeReveal,
        PreviewShape::CubeRevealDark,
        PreviewShape::PlaneReveal,
        PreviewShape::PlaneRevealDark,
        PreviewShape::Monkey,
    ];

    /// APE's menu label.
    pub fn label(self) -> &'static str {
        match self {
            PreviewShape::Sphere => "Sphere",
            PreviewShape::Cube => "Cube",
            PreviewShape::Plane => "Plane",
            PreviewShape::FxAnimPlane => "FxAnim Plane",
            PreviewShape::Cylinder => "Cylinder",
            PreviewShape::CubeReveal => "Cube Reveal",
            PreviewShape::CubeRevealDark => "Cube Reveal Dark",
            PreviewShape::PlaneReveal => "Plane Reveal",
            PreviewShape::PlaneRevealDark => "Plane Reveal Dark",
            PreviewShape::Monkey => "Monkey",
        }
    }

    /// The xmodel it draws; `None` for the sphere.
    pub fn xmodel(self) -> Option<&'static str> {
        Some(match self {
            PreviewShape::Sphere => return None,
            PreviewShape::Cube => "ape_preview_cube",
            PreviewShape::Plane => "ape_preview_plane",
            PreviewShape::FxAnimPlane => "ape_preview_fxanim_plane",
            PreviewShape::Cylinder => "ape_preview_cylinder",
            PreviewShape::CubeReveal => "ape_preview_cube_reveal",
            PreviewShape::CubeRevealDark => "ape_preview_cube_reveal_dark",
            PreviewShape::PlaneReveal => "ape_preview_plane_reveal",
            PreviewShape::PlaneRevealDark => "ape_preview_plane_reveal_dark",
            PreviewShape::Monkey => "ape_preview_monkey",
        })
    }

    /// The shape saved as `name` (its `Debug` name), any case.
    pub fn from_name(name: &str) -> Option<PreviewShape> {
        PreviewShape::ALL.into_iter().find(|s| format!("{s:?}").eq_ignore_ascii_case(name.trim()))
    }
}

/// The material preview's sphere (C# defaults: radius 16, 64 segments, 32 rings).
pub fn preview_sphere(material: &str) -> GpuMesh {
    sphere(material, 16.0, 64, 32)
}

fn pack(v: Vec3, w: i8) -> u32 {
    u32::from(snorm8(v.x) as u8) | (u32::from(snorm8(v.y) as u8) << 8) | (u32::from(snorm8(v.z) as u8) << 16) | (u32::from(w as u8) << 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_13_the_preview_sphere_has_the_c_sharp_layout() {
        let m = preview_sphere("x");
        let s = &m.surfaces[0];
        assert_eq!((s.vertices.len(), s.triangle_count), (65 * 33, 64 * 32 * 2));
        assert_eq!(s.vertices[0].position, Vec3::new(0.0, 0.0, 16.0));
        assert_eq!(s.indices[..6], [0, 1, 65, 1, 66, 65]);
    }

    #[test]
    fn ap_prev_13_a_saved_shape_reads_back_and_the_sphere_alone_needs_no_xmodel() {
        for s in PreviewShape::ALL {
            assert_eq!(PreviewShape::from_name(&format!("{s:?}").to_lowercase()), Some(s));
            assert_eq!(s.xmodel().is_none(), s == PreviewShape::Sphere);
        }
        assert_eq!(PreviewShape::from_name("Teapot"), None);
    }
}
