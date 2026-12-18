//! A model read from the install and evaluated on the CPU (C# `PreviewModelLoader.Prepare`, `PreparedPreviewModel`):
//! LOD meshes from the xmesh caches and every material evaluated through its techset with its images loaded. It holds
//! no GPU objects, so it is made on a worker, kept across device loss, and made into a [`super::GpuModel`] any number
//! of times.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, bail};
use ap_render_data::assets::gdt::GdtLookup;
use ap_render_data::assets::math::Vec3;
use ap_render_data::assets::xmesh::XMeshData;
use ap_render_data::assets::{GpuMesh, GpuSurface, Lz4Files, XModelLodSlots};
use ap_render_data::hashing::{AutoLodAlgo, XModelLodParameters};
use ap_render_data::shaders::ShaderStage;
use ap_render_data::techsets::{MaterialType, TechniqueDefinition, Techset, ToolsGfxTechnique, evaluate_material};
use ap_render_data::techsets::{EvaluatedMaterial, StageBinding};
use rayon::prelude::*;

use super::material::{PreparedImage, PreparedPass, StandIn, prepare_pass};
use crate::constants::{IDENTITY, M4};
use crate::data::RenderData;
use crate::passes::Technique;

/// How a model is prepared.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelOptions {
    /// The prefix APE previews with (rigid models: `mcs`).
    pub material_type: MaterialType,
    /// t30 `worldMatrix`.
    pub world: M4,
    /// t30 `sortDepth` of the main-view draws.
    pub sort_depth: f32,
    /// Only these techniques are built (`None`: the stage the material belongs to, plus its shadow).
    pub techniques: Option<Vec<Technique>>,
    /// Surfaces (by xmesh material name) not drawn, besides `skinOverride … nodraw`.
    pub hidden_materials: Vec<String>,
    /// A material that can't be built is a warning and its surfaces draw with `$default`, as APE does (hidden if that
    /// fails too), instead of failing the model.
    pub skip_broken_materials: bool,
    /// A plain surface under each decal surface (a material preview of a decal has nothing to land on otherwise).
    pub decal_underlay: bool,
    /// Auto LODs from this decimator's caches (Dragon); `None`: APE's own autogen caches.
    pub auto_lod: Option<AutoLodAlgo>,
}

impl Default for ModelOptions {
    fn default() -> Self {
        ModelOptions {
            material_type: MaterialType::ModelSiege,
            world: IDENTITY,
            sort_depth: 0.0,
            techniques: None,
            hidden_materials: Vec::new(),
            skip_broken_materials: false,
            decal_underlay: false,
            auto_lod: None,
        }
    }
}

/// The techniques of one material, by preview stage.
pub type MaterialPasses = HashMap<Technique, PreparedPass>;

pub struct PreparedModel {
    pub name: String,
    pub options: ModelOptions,
    pub lods: Vec<GpuMesh>,
    /// Surface material → replacement (`skinOverride`), keys lower-cased.
    pub overrides: HashMap<String, String>,
    /// Techniques per (overridden) material, lower-cased; `None`: neither it nor `$default` could be built.
    pub materials: HashMap<String, Option<Arc<MaterialPasses>>>,
    /// Materials drawn with `$default` instead.
    pub defaulted: HashSet<String>,
    pub warnings: Vec<String>,
}

/// The material APE draws a surface with when its own fails to load (`Material_GetCached`): `texture_assets\code.gdt`.
pub const DEFAULT_MATERIAL: &str = "$default";
/// The surface drawn under a decal in a material preview: a plain mid-grey `lit`, not in any GDT.
pub const DECAL_UNDERLAY_MATERIAL: &str = "$apex_decal_underlay";

impl PreparedModel {
    pub fn bounds(&self) -> (Vec3, Vec3) {
        if self.lods.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        let min = self.lods.iter().map(|m| m.bounds_min).fold(Vec3::splat(f32::MAX), Vec3::min);
        let max = self.lods.iter().map(|m| m.bounds_max).fold(Vec3::splat(f32::MIN), Vec3::max);
        (min, max)
    }

    pub fn triangle_count(&self, lod: usize) -> usize {
        self.lods.get(lod).map_or(0, |m| m.surfaces.iter().map(|s| s.triangle_count).sum())
    }

    pub fn has_bones(&self) -> bool {
        self.lods.first().is_some_and(GpuMesh::has_bones)
    }

    /// Materials that couldn't be built (drawn with `$default` or not at all).
    pub fn broken_material_count(&self) -> usize {
        self.materials.values().filter(|m| m.is_none()).count() + self.defaulted.len()
    }

    /// A material reads cb9 `time`: the model changes from frame to frame.
    pub fn reads_scene_time(&self) -> bool {
        self.materials.values().flatten().any(|m| m.values().any(|p| p.reads_scene_time))
    }

    /// Whether a material reads the preview's ADS state (a scope lens written for the preview).
    pub fn reads_aim(&self) -> bool {
        self.materials.values().flatten().any(|m| m.values().any(|p| p.reads_aim))
    }

    /// The material a surface draws with (`skinOverride` applied), lower-cased.
    pub fn surface_material(&self, surface: &GpuSurface) -> String {
        let m = surface.material.to_lowercase();
        self.overrides.get(&m).cloned().unwrap_or(m)
    }

    /// Drops the loaded image data once the model is on the GPU; a later create reads it again.
    pub fn release_image_data(&self) {
        for passes in self.materials.values().flatten() {
            for p in passes.values() {
                for i in &p.images {
                    i.release();
                }
            }
        }
    }
}

/// Reads and evaluates an xmodel (any thread): authored LODs from their xmesh caches (converting into Apex's cache
/// when allowed), then auto LODs until the first without a cache.
pub fn prepare_model(data: &RenderData, xmodel: &str, options: &ModelOptions) -> Result<PreparedModel> {
    let (lods, skin_override) = model_lods(data, xmodel, options)?;
    prepare_meshes(data, xmodel, lods, skin_override.as_deref(), options)
}

/// A material on one of APE's preview shapes (`ape_preview_cube` and the rest): the shape's LODs with every surface
/// drawn with `material`, as APE draws them. A decal lands on the shape's own material when its `skinOverride` names
/// one (the "Reveal Dark" shapes' black plastic), else on the plain underlay.
pub fn prepare_shape(data: &RenderData, material: &str, shape: &str, options: &ModelOptions) -> Result<PreparedModel> {
    let (mut lods, skin_override) = model_lods(data, shape, options)?;
    let underlay = parse_skin_override(skin_override.as_deref().unwrap_or_default())
        .into_values()
        .find(|m| !m.eq_ignore_ascii_case("nodraw"))
        .unwrap_or_else(|| DECAL_UNDERLAY_MATERIAL.to_owned());
    for s in lods.iter_mut().flat_map(|m| &mut m.surfaces) {
        material.clone_into(&mut s.material);
    }
    prepare_meshes_on(data, material, lods, None, options, &underlay)
}

/// An xmodel's LOD meshes and its `skinOverride`.
fn model_lods(data: &RenderData, xmodel: &str, options: &ModelOptions) -> Result<(Vec<GpuMesh>, Option<String>)> {
    let entry = data.gdt.find_typed(xmodel, "xmodel").with_context(|| format!("xmodel '{xmodel}' not found in the GDTs"))?;
    let fields: Vec<(&String, &String)> = entry.fields.iter().collect();
    let params = XModelLodParameters::from_gdt(&fields);
    let slots = XModelLodSlots::read(&entry.fields);
    if slots.is_empty() {
        bail!("{xmodel}: no LOD files");
    }
    let load = |loc: ap_render_data::assets::CacheLocation| -> Result<GpuMesh> {
        let mesh = match &loc.payload {
            Some(p) => XMeshData::parse(p, &loc.path.to_string_lossy())?,
            None => XMeshData::load(&loc.path, &Lz4Files)?,
        };
        Ok(GpuMesh::from_xmesh(&mesh)?)
    };
    // Authored LODs in parallel; a failure only counts if the list reaches that LOD.
    let authored: Vec<Option<Result<GpuMesh>>> = slots
        .par_iter()
        .map(|slot| {
            if slot.autogen {
                return None;
            }
            let bin = data.models.resolve_model_export_path(&slot.file);
            Some(data.models.find_xmesh(&bin, &params, 100, None).ok_or_else(|| {
                anyhow!("{xmodel}: no xmesh cache for {} (open the model in APE once to convert it)", bin.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
            }).and_then(load))
        })
        .collect();
    let mut lods = Vec::new();
    let mut source_faces = 0usize;
    for (slot, mesh) in slots.iter().zip(authored) {
        if let Some(mesh) = mesh {
            let mesh = mesh?;
            source_faces = mesh.surfaces.iter().map(|s| s.triangle_count).sum();
            lods.push(mesh);
            continue;
        }
        let algo = options.auto_lod.as_ref().filter(|a| source_faces >= a.gate_faces as usize);
        let bin = data.models.resolve_model_export_path(&slot.file);
        // The list ends, quietly, at the first auto LOD with no readable cache.
        let Some(loc) = data.models.find_autogen_xmesh(&bin, &params, slot.percent.max(0) as u32, algo) else { break };
        match load(loc) {
            Ok(m) => lods.push(m),
            Err(_) => break,
        }
    }
    Ok((lods, entry.fields.get("skinOverride").cloned()))
}

/// [`prepare_model`] for meshes that aren't an xmodel's (the material preview's sphere): each surface draws with the
/// material it names.
pub fn prepare_meshes(data: &RenderData, name: &str, lods: Vec<GpuMesh>, skin_override: Option<&str>, options: &ModelOptions) -> Result<PreparedModel> {
    prepare_meshes_on(data, name, lods, skin_override, options, DECAL_UNDERLAY_MATERIAL)
}

/// [`prepare_meshes`], a decal (under [`ModelOptions::decal_underlay`]) drawn over `underlay`.
fn prepare_meshes_on(data: &RenderData, name: &str, lods: Vec<GpuMesh>, skin_override: Option<&str>, options: &ModelOptions, underlay: &str) -> Result<PreparedModel> {
    let overrides = parse_skin_override(skin_override.unwrap_or_default());
    let hidden: HashSet<String> = options.hidden_materials.iter().map(|m| m.to_lowercase()).collect();
    // Distinct materials in surface order.
    let mut names: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for s in lods.iter().flat_map(|m| &m.surfaces) {
        let surface = s.material.to_lowercase();
        let material = overrides.get(&surface).cloned().unwrap_or_else(|| s.material.clone());
        if material.eq_ignore_ascii_case("nodraw") || hidden.contains(&surface) || !seen.insert(material.to_lowercase()) {
            continue;
        }
        names.push(material);
    }
    let prepared: Vec<Result<MaterialPasses>> = names.par_iter().map(|m| prepare_material(data, m, options)).collect();
    let mut results = Vec::new();
    for (n, r) in names.iter().zip(prepared) {
        match r {
            Ok(p) => results.push(Ok(p)),
            Err(e) if options.skip_broken_materials => results.push(Err(format!("{n}: {e:#}"))),
            Err(e) => return Err(e.context(format!("material {n}"))),
        }
    }
    // A material that fails to load draws with "$default", built once.
    let mut fallback: Option<Arc<MaterialPasses>> = None;
    let mut fallback_error = None;
    if results.iter().any(Result::is_err) {
        match prepare_material(data, DEFAULT_MATERIAL, options) {
            Ok(p) => fallback = Some(Arc::new(p)),
            Err(e) => fallback_error = Some(format!("{DEFAULT_MATERIAL}: {e:#}")),
        }
    }
    let mut warnings = Vec::new();
    let mut materials = HashMap::new();
    let mut defaulted = HashSet::new();
    for (n, r) in names.iter().zip(results) {
        let passes = match r {
            Ok(p) => {
                for pass in p.values() {
                    warnings.extend(pass.warnings.iter().cloned());
                }
                Some(Arc::new(p))
            }
            Err(e) => {
                warnings.push(e);
                if fallback.is_some() {
                    defaulted.insert(n.to_lowercase());
                }
                fallback.clone()
            }
        };
        materials.insert(n.to_lowercase(), passes);
    }
    match (&fallback, fallback_error) {
        (Some(f), _) => warnings.extend(f.values().flat_map(|p| p.warnings.iter().cloned())),
        (None, Some(e)) => warnings.push(e),
        _ => {}
    }
    let mut model = PreparedModel { name: name.to_owned(), options: options.clone(), lods, overrides, materials, defaulted, warnings };
    if options.decal_underlay {
        underlay_decals(data, &mut model, underlay);
    }
    dedupe_warnings(&mut model.warnings);
    Ok(model)
}

/// `skinOverride` as surface material (lower-cased) → material.
fn parse_skin_override(skin_override: &str) -> HashMap<String, String> {
    let mut overrides = HashMap::new();
    // GDT values are raw: lines are separated by the literal text \r\n (real line breaks accepted too).
    for line in skin_override.replace("\\r\\n", "\n").replace("\\n", "\n").split(['\r', '\n']) {
        let parts: Vec<&str> = line.split([' ', '\t']).filter(|p| !p.is_empty()).collect();
        if parts.len() == 2 {
            overrides.insert(parts[0].to_lowercase(), parts[1].to_owned());
        }
    }
    overrides
}

/// Drops repeats of a warning, keeping the first, so a converter that can't run is reported once per model.
fn dedupe_warnings(warnings: &mut Vec<String>) {
    let mut seen = HashSet::new();
    warnings.retain(|w| seen.insert(w.clone()));
}

/// Each surface drawn only as a decal gets a twin with `underlay` under it. A tessellated decal's twin draws through
/// the decal's own vertex, hull and domain programs (with the underlay's pixel program and state), so it has the
/// decal's relief and the decal lands on it exactly.
fn underlay_decals(data: &RenderData, model: &mut PreparedModel, underlay: &str) {
    let is_decal = |model: &PreparedModel, s: &GpuSurface| {
        model.materials.get(&model.surface_material(s)).and_then(Option::as_ref).is_some_and(|p| p.contains_key(&Technique::GbufferDecal) || p.contains_key(&Technique::LitDecal))
    };
    if !model.lods.iter().any(|m| m.surfaces.iter().any(|s| is_decal(model, s))) {
        return;
    }
    let options = ModelOptions { techniques: None, ..model.options.clone() };
    match prepare_material(data, underlay, &options) {
        Ok(p) => {
            model.warnings.extend(p.values().flat_map(|x| x.warnings.iter().cloned()));
            model.materials.insert(underlay.to_lowercase(), Some(Arc::new(p)));
        }
        Err(e) => {
            model.warnings.push(format!("decal underlay: {e:#}"));
            return;
        }
    }
    let mut twins: HashMap<String, String> = HashMap::new();
    let decals: Vec<String> = model.lods.iter().flat_map(|m| &m.surfaces).filter(|s| is_decal(model, s)).map(|s| model.surface_material(s)).collect();
    for decal in decals {
        if twins.contains_key(&decal) {
            continue;
        }
        let tessellated = model.materials.get(&decal).and_then(Option::as_ref).and_then(|p| p.get(&Technique::GbufferDecal)).filter(|p| p.tessellates());
        let base = model.materials.get(&underlay.to_lowercase()).and_then(Option::as_ref);
        let twin = match (tessellated, base) {
            (Some(decal_pass), Some(base)) => base.get(&Technique::Gbuffer).and_then(|u| through_tessellation(u, decal_pass)).map(|pass| {
                let name = format!("{}|{decal}", underlay.to_lowercase());
                let mut passes = MaterialPasses::new();
                passes.insert(Technique::Gbuffer, pass);
                model.materials.insert(name.clone(), Some(Arc::new(passes)));
                name
            }),
            _ => None,
        };
        twins.insert(decal, twin.unwrap_or_else(|| underlay.to_owned()));
    }
    let lods = std::mem::take(&mut model.lods);
    model.lods = lods
        .into_iter()
        .map(|mut mesh| {
            let mut surfaces = Vec::new();
            for s in mesh.surfaces.drain(..) {
                if let Some(twin) = twins.get(&model.surface_material(&s)) {
                    surfaces.push(GpuSurface { material: twin.clone(), ..s.clone() });
                }
                surfaces.push(s);
            }
            mesh.surfaces = surfaces;
            mesh
        })
        .collect();
}

/// `base`'s pass drawn through `geometry`'s tessellation: `geometry`'s stages and images up to the domain program,
/// `base`'s pixel program, images and state. `None` when the two programs don't link (the pixel program reads an input
/// the domain program doesn't write).
fn through_tessellation(base: &PreparedPass, geometry: &PreparedPass) -> Option<PreparedPass> {
    let pixel = base.stages.iter().find(|s| s.stage.stage == ShaderStage::Pixel)?;
    let domain = geometry.stages.iter().find(|s| s.stage.stage == ShaderStage::Domain)?;
    if !links(domain, pixel) {
        return None;
    }
    let stages: Vec<_> = geometry.stages.iter().filter(|s| s.stage.stage != ShaderStage::Pixel).cloned().chain(std::iter::once(pixel.clone())).collect();
    let names = |stage: &StageBinding| stage.textures.iter().map(|t| t.binding.name.to_lowercase()).collect::<Vec<_>>();
    let bound: HashSet<String> = geometry.stages.iter().filter(|s| s.stage.stage != ShaderStage::Pixel).flat_map(names).collect();
    let images = geometry.images.iter().filter(|i| bound.contains(&i.binding_name.to_lowercase())).chain(&base.images).map(PreparedImage::duplicate).collect();
    Some(PreparedPass {
        technique: TechniqueDefinition { name: format!("{} through {}", base.technique.name, geometry.technique.name), ..base.technique.clone() },
        stages,
        images,
        warnings: base.warnings.clone(),
        missing_images: base.missing_images.clone(),
        reads_scene_time: base.reads_scene_time || geometry.reads_scene_time,
        reads_aim: base.reads_aim,
        primitive: geometry.primitive.clone(),
        stand_in: None,
    })
}

/// The techset whose tessellation shows a height decal's height in the preview (its domain program raises the surface
/// by Height x Height Map x reveal when nothing is under it; blak `lit_decal_reveal_height`).
pub const HEIGHT_PREVIEW_TECHSET: &str = "lit_decal_reveal_height";

/// A height decal that doesn't tessellate (`lit_decal_reveal_plus_height`, a volume decal) drawn through
/// [`HEIGHT_PREVIEW_TECHSET`]'s tessellation with its own pixel program, so the preview shows its height (Radiant draws
/// it as it is). `None` when that techset isn't there or the programs don't link.
fn height_preview(data: &RenderData, fields: &HashMap<String, String>, own: &PreparedPass, options: &ModelOptions) -> Option<PreparedPass> {
    let techset = data.techsets().ok()?.load(HEIGHT_PREVIEW_TECHSET, options.material_type).ok()?;
    let mut values = evaluate_material(&techset, fields, None);
    without_tool_depth(&mut values);
    let geometry = prepare_pass(data, &values, techset.technique_for(ToolsGfxTechnique::Gbuffer)?).ok()?;
    geometry.tessellates().then(|| through_tessellation(own, &geometry)).flatten()
}

/// Black for the plugin-bound scene depth and viewport ([`TOOL_BOUND_DEPTH`]).
fn without_tool_depth(values: &mut EvaluatedMaterial) {
    for t in values.textures.values_mut().filter(|t| TOOL_BOUND_DEPTH.iter().any(|n| t.name.eq_ignore_ascii_case(n))) {
        "$black_reveal".clone_into(&mut t.image_name);
    }
}

/// Whether `pixel` reads only what `domain` writes, where it writes it (same semantic, register and components).
fn links(domain: &StageBinding, pixel: &StageBinding) -> bool {
    pixel.reflection.inputs.iter().filter(|i| i.system_value == 0 && i.read_write_mask != 0).all(|i| {
        domain.reflection.outputs.iter().any(|o| {
            o.semantic_name.eq_ignore_ascii_case(&i.semantic_name) && o.semantic_index == i.semantic_index && o.register == i.register && o.mask & i.read_write_mask == i.read_write_mask
        })
    })
}

/// The preview stage a techset draws in: SSS forward (+ its depth prepass) for subsurface scattering, the deferred or
/// forward decal stage for decals, else the G-buffer if it has one, else OIT, else lit forward, else emissive; plus
/// "build shadowmap depth" when present.
fn prepare_material(data: &RenderData, material: &str, options: &ModelOptions) -> Result<MaterialPasses> {
    let (material_type, fields, techset) = material_techset(data, material, options)?;
    let mut values = evaluate_material(&techset, &fields, None);
    without_tool_depth(&mut values);
    let want = options.techniques.as_deref();
    let mut result = MaterialPasses::new();
    let mut add = |t: Technique, slot: ToolsGfxTechnique, requested_as: Option<Technique>| -> Result<()> {
        if want.is_some_and(|w| !w.contains(&requested_as.unwrap_or(t))) {
            return Ok(());
        }
        if let Some(technique) = techset.technique_for(slot) {
            let mut pass = prepare_pass(data, &values, technique)?;
            // A tessellated technique keeps an untessellated stand-in for a device that can't make it; one the preview
            // can't draw at all (a geometry shader, a patch size that isn't a triangle's) is replaced by it now.
            if pass.primitive.is_err() || pass.tessellates() {
                let stand_in = stand_in(data, &material_type, &fields, slot, options).map(Arc::new);
                if let Err(reason) = &pass.primitive {
                    let s = stand_in.with_context(|| format!("{}: {reason}, and no untessellated technique stands in for it", technique.name))?;
                    let mut replacement = prepare_pass(data, &s.material, &s.technique)?;
                    replacement.warnings.insert(0, format!("{material}: {} drawn as {}'s: {reason}", technique.name, s.label));
                    pass = replacement;
                } else {
                    pass.stand_in = stand_in;
                }
            }
            result.insert(t, pass);
        }
        Ok(())
    };
    const IS_OPAQUE: u32 = 0x4;
    const IS_EMISSIVE: u32 = 0x40;
    const IS_SSS: u32 = 0x200_0000;
    const IS_GBUFFER: u32 = 0x2;
    const IS_DECAL: u32 = 0x8;
    let flags = techset.globals.render_flags.0;
    let has = |slot| techset.technique_for(slot).is_some();
    // Render class 3, lit-forward opaque: its "forward opaque" state writes no depth, so the Prepass stage lays it down.
    let lit_prepass = flags & IS_OPAQUE != 0;
    // Render class 4 (isOpaque, neither isGbuffer nor isEmissive, isSubSurfaceScattering): RENDER_STAGE_LIT_FORWARD_SSS_OPAQUE.
    let sss = flags & (IS_OPAQUE | IS_GBUFFER | IS_EMISSIVE | IS_SSS) == IS_OPAQUE | IS_SSS && has(ToolsGfxTechnique::Lit);
    // Decals: class 6 with isGbuffer, else 7.
    let decal = flags & (IS_OPAQUE | IS_DECAL) == IS_DECAL;
    if sss && want.is_none_or(|w| w.contains(&Technique::Sss)) {
        add(Technique::Sss, ToolsGfxTechnique::Lit, None)?;
        add(Technique::SssPrepass, ToolsGfxTechnique::DepthPrepass, Some(Technique::Sss))?;
    } else if want.is_none() && decal {
        if flags & IS_GBUFFER != 0 {
            add(Technique::GbufferDecal, ToolsGfxTechnique::Gbuffer, None)?;
        } else {
            add(Technique::LitDecal, ToolsGfxTechnique::Lit, None)?;
        }
    } else if want.is_none() {
        if has(ToolsGfxTechnique::Gbuffer) {
            add(Technique::Gbuffer, ToolsGfxTechnique::Gbuffer, None)?;
        } else if has(ToolsGfxTechnique::Oit) {
            add(Technique::Oit, ToolsGfxTechnique::Oit, None)?;
        } else if has(ToolsGfxTechnique::Lit) {
            add(Technique::Lit, ToolsGfxTechnique::Lit, None)?;
            if lit_prepass {
                add(Technique::LitPrepass, ToolsGfxTechnique::DepthPrepass, None)?;
            }
        } else {
            add(Technique::Emissive, ToolsGfxTechnique::Unlit, None)?;
        }
    } else {
        add(Technique::Gbuffer, ToolsGfxTechnique::Gbuffer, None)?;
        add(Technique::Oit, ToolsGfxTechnique::Oit, None)?;
        add(Technique::Lit, ToolsGfxTechnique::Lit, None)?;
        if !has(ToolsGfxTechnique::Gbuffer) && lit_prepass {
            add(Technique::LitPrepass, ToolsGfxTechnique::DepthPrepass, None)?;
        }
        let emissive = if has(ToolsGfxTechnique::Lit) { ToolsGfxTechnique::Lit } else { ToolsGfxTechnique::Unlit };
        add(Technique::Emissive, emissive, None)?;
    }
    add(Technique::ShadowDepth, ToolsGfxTechnique::BuildShadowmapDepth, None)?;
    // A height decal that doesn't tessellate shows its height through the height decal's tessellation.
    if want.is_none()
        && values.constants.contains_key("heightDecalHeight")
        && let Some(own) = result.get(&Technique::GbufferDecal).filter(|p| !p.tessellates())
        && let Some(pass) = height_preview(data, &fields, own, options)
    {
        result.insert(Technique::GbufferDecal, pass);
    }
    // APE fails a material whose image can't be loaded (Material_ResolveTextures), so it draws with $default too.
    if options.skip_broken_materials
        && let Some(image) = result.values().flat_map(|p| p.missing_images.iter()).next()
    {
        bail!("failed to load image '{image}'");
    }
    Ok(result)
}

/// The scene depth and viewport a conforming decal's domain shader reads (the blak `*_conform` decals), which Radiant's
/// TessTopology plugin binds over the techset's white placeholders. The preview has no such plugin: black is "nothing
/// under it", so the search finds no surface and the decal stays flat on its underlay.
const TOOL_BOUND_DEPTH: [&str; 2] = ["iSceneDepth", "iConformViewport"];

/// A material's `materialType`, its fields over `material.awi`'s defaults, and its techset.
fn material_techset(data: &RenderData, material: &str, options: &ModelOptions) -> Result<(String, HashMap<String, String>, Arc<Techset>)> {
    let own: HashMap<String, String> = if material == DECAL_UNDERLAY_MATERIAL {
        HashMap::from([("materialType".to_owned(), "lit".to_owned()), ("colorTint".to_owned(), "0.5 0.5 0.5 1".to_owned())])
    } else {
        data.gdt.find_typed(material, "material").with_context(|| format!("material '{material}' not found in the GDTs"))?.fields
    };
    let mut fields = data.material_defaults().clone();
    for (k, v) in &own {
        fields.insert(k.clone(), v.clone());
    }
    let material_type = own.get("materialType").cloned().unwrap_or_default();
    let techset = data.techsets()?.load(&material_type, options.material_type)?;
    Ok((material_type, fields, techset))
}

/// `lit_…_tess` → `lit_…`: the untessellated techset a tessellated one is (by naming convention) a version of.
pub fn untessellated_type(material_type: &str) -> Option<&str> {
    let t = material_type.trim();
    let cut = t.len().checked_sub("_tess".len())?;
    (cut > 0 && t.is_char_boundary(cut) && t[cut..].eq_ignore_ascii_case("_tess")).then(|| &t[..cut])
}

/// What draws a tessellated technique's slot without tessellation: the untessellated techset of the same name with
/// the material's own values, else `$default`'s (the preview's approximation of any material). `None` when neither
/// has a plain technique there.
fn stand_in(data: &RenderData, material_type: &str, fields: &HashMap<String, String>, slot: ToolsGfxTechnique, options: &ModelOptions) -> Option<StandIn> {
    let plain = |label: &str, techset: &Techset, fields: &HashMap<String, String>| {
        let technique = techset.technique_for(slot)?.clone();
        let s = StandIn { label: label.to_owned(), material: evaluate_material(techset, fields, None), technique };
        s.is_plain().then_some(s)
    };
    let variant = untessellated_type(material_type)
        .and_then(|name| Some((name, data.techsets().ok()?.load(name, options.material_type).ok()?)))
        .and_then(|(name, techset)| plain(name, &techset, fields));
    variant.or_else(|| {
        let (_, fields, techset) = material_techset(data, DEFAULT_MATERIAL, options).ok()?;
        plain(DEFAULT_MATERIAL, &techset, &fields)
    })
}

#[cfg(test)]
mod tests {
    use super::{dedupe_warnings, untessellated_type};

    #[test]
    fn ap_rnd_tess_a_tessellated_techset_names_its_untessellated_version() {
        assert_eq!(untessellated_type("lit_advanced_fullspec_parallax_tess"), Some("lit_advanced_fullspec_parallax"));
        assert_eq!(untessellated_type(" Lit_Blend_TESS "), Some("Lit_Blend"));
        assert_eq!(untessellated_type("lit_advanced_fullspec"), None);
        assert_eq!(untessellated_type("_tess"), None);
        assert_eq!(untessellated_type(""), None);
    }

    #[test]
    fn ap_convmsg_fix_a_repeated_warning_is_kept_once_in_order() {
        let mut w: Vec<String> = ["a", "b", "a", "c", "b"].iter().map(|s| s.to_string()).collect();
        dedupe_warnings(&mut w);
        assert_eq!(w, ["a", "b", "c"]);
    }
}
