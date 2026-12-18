//! A techsetdef instantiated for one material type (C# `Techset`, `TechniqueDefinition`, `TechniqueStage`,
//! `TechsetGlobals`, and the build half of `TechsetdefLibrary`): its techniques with their shader variants and states,
//! and its material elements with their GDT bindings.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use super::elements::{
    ConstantElement, ElementBody, GdtBinding, ImageClass, MaterialElement, MaterialElementKind, SamplerElement,
    TextureElement,
};
use super::refs::gdt_refs;
use super::states::{StateDescription, compile_state};
use super::syntax::{TsBlock, TsFields, TsValue, ValueKind};
use super::types::{MaterialRenderFlags, MaterialType, ToolsGfxTechnique, toolsgfx_define};
use super::unit::TechsetUnit;
use crate::shaders::{ShaderDefine, ShaderStage, ShaderVariantKey};

/// The stage keys a technique may set, in the order stages are built.
pub(crate) const STAGE_KEYS: [&str; 7] = ["vs", "ls", "hs", "ds", "gs", "ps", "cs"];

/// The techsetdef `Globals` element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechsetGlobals {
    pub category: Option<String>,
    pub display_name: Option<String>,
    pub render_flags_name: Option<String>,
    pub render_flags: MaterialRenderFlags,
    pub available_prefixes: Vec<MaterialType>,
    pub deprecated: bool,
    pub game_only: bool,
    pub radiant_only: bool,
}

/// One shader stage of a technique: everything that finds its DXBC in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TechniqueStage {
    pub stage: ShaderStage,
    /// The techsetdef key: `vs`, `ls`, `hs`, `ds`, `gs`, `ps` or `cs`.
    pub key: String,
    /// The named shader declaration the stage uses (`vs_generic`), if any.
    pub decl_name: Option<String>,
    /// The HLSL source (the stage's `source`, else the technique's).
    pub source: String,
    pub entry_point: String,
    pub target: String,
    /// The `vertexDecl` of a VS or LS stage (ToolsGfx meshes use `"generic"`).
    pub vertex_decl: Option<String>,
    /// The full ordered define list: the stage declaration's defines, `TOOLSGFX 1`, the material type's defines, then
    /// the technique's (parent first, then `+=`). Exactly what the cache key hashes.
    pub defines: Vec<ShaderDefine>,
}

impl TechniqueStage {
    /// The key [`ShaderCache::load`](crate::shaders::ShaderCache::load) takes.
    pub fn variant_key(&self) -> ShaderVariantKey {
        ShaderVariantKey {
            source: self.source.clone(),
            stage: self.stage,
            defines: self.defines.clone(),
            entry: Some(self.entry_point.clone()),
            target: Some(self.target.clone()),
        }
    }
}

/// A resolved `Technique` element.
#[derive(Clone, Debug)]
pub struct TechniqueDefinition {
    pub name: String,
    /// The ToolsGfx slot it fills, or `None` when ToolsGfx never draws it.
    pub slot: Option<ToolsGfxTechnique>,
    pub parent: Option<String>,
    /// The State element's name (the technique's own name for an inline state).
    pub state_name: Option<String>,
    /// The compiled pipeline state; `None` when the technique names none (or a state that doesn't exist).
    pub state: Option<Arc<StateDescription>>,
    /// The technique's `source`, every stage's default.
    pub source: Option<String>,
    /// The technique's defines, inherited ones included.
    pub technique_defines: Vec<ShaderDefine>,
    pub stages: Vec<TechniqueStage>,
}

impl TechniqueDefinition {
    pub fn stage(&self, stage: ShaderStage) -> Option<&TechniqueStage> {
        self.stages.iter().find(|s| s.stage == stage)
    }
}

/// A techsetdef instantiated for one [`MaterialType`].
pub struct Techset {
    /// The techsetdef's name (a material's GDT `materialType`, e.g. `lit_advanced_fullspec`).
    pub name: String,
    pub material_type: MaterialType,
    pub file_path: PathBuf,
    /// The files read, in include order (the techsetdef itself first).
    pub files: Vec<PathBuf>,
    pub globals: TechsetGlobals,
    /// Every `Technique` (templates excluded), in declaration order.
    pub techniques: Vec<TechniqueDefinition>,
    /// Every material element, in declaration order.
    pub elements: Vec<MaterialElement>,
    pub(crate) unit: Arc<TechsetUnit>,
    states: StateCache,
}

impl std::fmt::Debug for Techset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Techset({}{})", self.material_type.prefix(), self.name)
    }
}

impl Techset {
    /// Parser and resolver warnings (unresolved includes, unknown names, ...).
    pub fn warnings(&self) -> Vec<String> {
        self.unit.warnings()
    }

    pub fn technique(&self, name: &str) -> Option<&TechniqueDefinition> {
        self.techniques.iter().find(|t| t.name == name)
    }

    /// The technique filling a ToolsGfx slot (`browser` falls back to `unlit`, as in APE).
    pub fn technique_for(&self, slot: ToolsGfxTechnique) -> Option<&TechniqueDefinition> {
        self.technique(slot.name()).or_else(|| {
            (slot == ToolsGfxTechnique::Browser).then(|| self.technique(ToolsGfxTechnique::Unlit.name())).flatten()
        })
    }

    pub fn element(&self, name: &str) -> Option<&MaterialElement> {
        self.elements.iter().find(|e| e.name == name)
    }

    /// Any State element of the unit, compiled, by name (`None` when there is none). Compiled once.
    pub fn state(&self, name: &str) -> Option<Arc<StateDescription>> {
        self.states.get(&self.unit, name)
    }
}

/// Compiled states by name, `None` for a name that doesn't exist.
#[derive(Default)]
struct StateCache(Mutex<HashMap<String, Option<Arc<StateDescription>>>>);

impl StateCache {
    fn get(&self, unit: &TechsetUnit, name: &str) -> Option<Arc<StateDescription>> {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = map.get(name) {
            return cached.clone();
        }
        let desc = unit.resolve_named("State", name).map(|f| Arc::new(compile_state(unit, name, &f)));
        map.insert(name.to_owned(), desc.clone());
        desc
    }
}

pub(crate) fn is_true(s: Option<&str>) -> bool {
    s.is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
}

/// Builds the techset of one parsed unit, in the C#'s order: globals, elements, then techniques.
pub(crate) fn build(name: String, material_type: MaterialType, file_path: PathBuf, files: Vec<PathBuf>, unit: TechsetUnit) -> Techset {
    let unit = Arc::new(unit);
    let globals = build_globals(&unit);
    let elements = build_elements(&unit);
    let states = StateCache::default();
    // One technique per name a block declares (`Technique( "unlit", "lit" )`), unless a later block took the name.
    let mut techniques = Vec::new();
    for (i, b) in unit.declarations().filter(|(_, b)| b.ty == "Technique") {
        for name in b.names().into_iter().filter(|n| unit.find(&b.ty, n) == Some(i)) {
            techniques.push(build_technique(&unit, &states, i, b, name, material_type));
        }
    }
    Techset { name, material_type, file_path, files, globals, techniques, elements, unit, states }
}

fn build_globals(unit: &TechsetUnit) -> TechsetGlobals {
    let g = unit.declarations().filter(|(_, b)| b.ty == "Globals").last().map_or_else(TsFields::default, |(i, _)| unit.resolve(i));
    let flags_name = g.text("renderFlags").map(str::to_owned);
    let mut flags = 0u32;
    if let Some(fname) = &flags_name {
        match unit.resolve_named("RenderFlags", fname) {
            None => unit.warn(format!("RenderFlags '{fname}' not found")),
            Some(rf) => {
                for key in rf.keys() {
                    let Some(bit) = MaterialRenderFlags::parse_flag(key) else {
                        unit.warn(format!("RenderFlags '{fname}': unknown flag '{key}'"));
                        continue;
                    };
                    if is_true(rf.text(key)) {
                        flags |= bit;
                    } else {
                        flags &= !bit;
                    }
                }
            }
        }
    }
    let mut prefixes = Vec::new();
    for p in g.text("availablePrefixes").unwrap_or("").split(' ').filter(|p| !p.is_empty()) {
        match MaterialType::from_prefix(p) {
            Some(t) => prefixes.push(t),
            None => unit.warn(format!("Globals: unknown prefix '{p}'")),
        }
    }
    TechsetGlobals {
        category: g.text("category").map(str::to_owned),
        display_name: g.text("displayName").map(str::to_owned),
        render_flags_name: flags_name,
        render_flags: MaterialRenderFlags(flags),
        available_prefixes: prefixes,
        deprecated: is_true(g.text("deprecated")),
        game_only: is_true(g.text("gameOnly")),
        radiant_only: is_true(g.text("radiantOnly")),
    }
}

fn build_technique(
    unit: &TechsetUnit,
    states: &StateCache,
    index: usize,
    block: &TsBlock,
    name: &str,
    material_type: MaterialType,
) -> TechniqueDefinition {
    let body = unit.resolve(index);
    let strings = body.strings("defines");
    let technique_defines = ShaderDefine::parse_list(strings.iter().map(String::as_str));
    let technique_source = body.text("source").map(str::to_owned);

    let (mut state_name, mut state) = (None, None);
    if let Some(sv) = body.first("state") {
        if sv.is_text() {
            state_name = Some(sv.text.clone());
            state = states.get(unit, &sv.text);
            if state.is_none() {
                unit.warn(format!("Technique '{name}': State '{}' not found", sv.text));
            }
        } else if sv.kind == ValueKind::Call {
            state_name = Some(name.to_owned());
            let fields = unit.resolve_inline("State", sv);
            state = Some(Arc::new(compile_state(unit, name, &fields)));
        }
    }

    let mut stages = Vec::new();
    for key in STAGE_KEYS {
        let Some(v) = body.first(key) else { continue };
        let Some(sb) = stage_fields(unit, key, v) else { continue };
        let decl = if v.is_text() { Some(v.text.clone()) } else { v.parent.clone() };
        let Some(source) = sb.text("source").map(str::to_owned).or_else(|| technique_source.clone()) else {
            unit.warn(format!("Technique '{name}' stage {key}: no source"));
            continue;
        };
        let stage = match key {
            "vs" | "ls" => ShaderStage::Vertex,
            "hs" => ShaderStage::Hull,
            "ds" => ShaderStage::Domain,
            "gs" => ShaderStage::Geometry,
            "ps" => ShaderStage::Pixel,
            _ => ShaderStage::Compute,
        };
        let stage_strings = sb.strings("defines");
        let mut defines = ShaderDefine::parse_list(stage_strings.iter().map(String::as_str));
        defines.push(toolsgfx_define());
        defines.extend(material_type.defines());
        defines.extend(technique_defines.iter().cloned());
        stages.push(TechniqueStage {
            stage,
            key: key.to_owned(),
            decl_name: decl,
            source,
            entry_point: if key == "ls" { "ls_main".to_owned() } else { stage.default_entry().to_owned() },
            target: stage.target().to_owned(),
            vertex_decl: sb.text("vertexDecl").map(str::to_owned),
            defines,
        });
    }

    TechniqueDefinition {
        name: name.to_owned(),
        slot: ToolsGfxTechnique::from_name(name),
        parent: block.parent.clone(),
        state_name,
        state,
        source: technique_source,
        technique_defines,
        stages,
    }
}

/// A technique stage's fields: a named shader declaration (`ps = "ps_lit"`) or an inline one
/// (`ps = PixelShader() : "parent" { ... }`); `None` for anything else.
pub(crate) fn stage_fields(unit: &TechsetUnit, key: &str, v: &TsValue) -> Option<TsFields> {
    let decl_type = match key {
        "vs" => "VertexShader",
        "ls" => "LocalShader",
        "hs" => "HullShader",
        "ds" => "DomainShader",
        "gs" => "GeometryShader",
        "ps" => "PixelShader",
        _ => "ComputeShader",
    };
    if v.is_text() {
        return Some(unit.resolve_named(decl_type, &v.text).unwrap_or_default());
    }
    (v.kind == ValueKind::Call).then(|| unit.resolve_inline(decl_type, v))
}

fn build_elements(unit: &TechsetUnit) -> Vec<MaterialElement> {
    let mut list = Vec::new();
    for (i, b) in unit.declarations() {
        if b.name().is_empty() {
            continue;
        }
        let fields = unit.resolve(i);
        let name = b.name().to_owned();
        if b.ty == "Texture" {
            list.push(build_texture(name, fields));
        } else if b.ty == "Sampler" {
            let args: Vec<Arc<TsValue>> = b.args.iter().skip(1).cloned().collect();
            list.push(sampler(name, fields, args));
        } else if let Some(kind) = MaterialElementKind::of_constant_type(&b.ty) {
            let gdt_bindings = bindings(&fields, &[]);
            let expression_template = template(&fields);
            let body = ElementBody::Constant(ConstantElement { expression_template });
            list.push(MaterialElement { name, kind, gdt_bindings, body, fields });
        }
    }

    // Samplers declared inside a technique's shader stage (`ps = PixelShader() { s = Sampler("no tile", ...) }`, as
    // emblem.techsetdef does): material samplers like the top-level ones, bound by name. A top-level element of the
    // same name wins.
    let mut names: HashSet<String> = list.iter().map(|e| e.name.clone()).collect();
    let techniques: Vec<usize> = unit.declarations().filter(|(_, b)| b.ty == "Technique").map(|(i, _)| i).collect();
    for t in techniques {
        let body = unit.resolve(t);
        for key in STAGE_KEYS {
            let Some(v) = body.first(key) else { continue };
            let Some(stage) = stage_fields(unit, key, v) else { continue };
            for name in stage.keys() {
                let Some(s) = stage.first(name).filter(|s| s.kind == ValueKind::Call && s.text == "Sampler") else {
                    continue;
                };
                if !names.insert(name.clone()) {
                    continue;
                }
                let mut fields = TsFields::default();
                if let Some(statements) = &s.body {
                    fields.apply(statements);
                }
                list.push(sampler(name.clone(), fields, s.args.clone()));
            }
        }
    }
    list
}

fn sampler(name: String, fields: TsFields, args: Vec<Arc<TsValue>>) -> MaterialElement {
    let gdt_bindings = bindings(&fields, &args);
    let body = ElementBody::Sampler(SamplerElement { args });
    MaterialElement { name, kind: MaterialElementKind::Sampler, gdt_bindings, body, fields }
}

fn build_texture(name: String, fields: TsFields) -> MaterialElement {
    let mut iv = fields.first("image").cloned();
    if let Some(v) = iv.clone().filter(|v| v.kind == ValueKind::Call) {
        if let Some(a) = v.args.first() {
            iv = Some(a.clone());
        } else if let Some(body) = &v.body {
            // The block form: image = Image() { map = <field, $default> } (tint masks, reveal maps).
            iv = body.iter().rev().find(|s| s.key == "map").and_then(|s| s.values.first().cloned());
        }
    }
    let (mut image, mut literal_image) = (None, None);
    if let Some(v) = &iv {
        if v.kind == ValueKind::GdtRef {
            image = Some(GdtBinding { field: v.text.clone(), default: v.ref_default.as_ref().map(|d| d.text.clone()) });
        } else if v.is_text() {
            literal_image = Some(v.text.clone());
        }
    }
    let semantics = fields.strings("semantic");
    let mut classes: Vec<ImageClass> = Vec::new();
    for c in semantics.iter().filter_map(|s| ImageClass::from_semantic(s)) {
        if !classes.contains(&c) {
            classes.push(c);
        }
    }
    if classes.is_empty() {
        classes.push(ImageClass::Color);
    }
    let texture = TextureElement {
        image: image.clone(),
        literal_image,
        semantics,
        classes,
        usage: fields.text("usage").map(str::to_owned),
        is_ref: is_true(fields.text("ref")),
    };
    MaterialElement {
        name,
        kind: MaterialElementKind::Texture,
        gdt_bindings: image.into_iter().collect(),
        body: ElementBody::Texture(texture),
        fields,
    }
}

fn template(f: &TsFields) -> String {
    if let Some(v) = f.first("value") {
        return v.to_string();
    }
    ["x", "y", "z", "w"]
        .iter()
        .filter(|a| f.has(a))
        .filter_map(|a| f.first(a).map(|v| format!("{a} = {v}")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every GDT field reference reachable from an element's value fields (its tweak left out), distinct, first first.
fn bindings(f: &TsFields, extra: &[Arc<TsValue>]) -> Vec<GdtBinding> {
    fn walk(v: &TsValue, out: &mut Vec<GdtBinding>) {
        match v.kind {
            ValueKind::GdtRef => {
                out.push(GdtBinding { field: v.text.clone(), default: v.ref_default.as_ref().map(|d| d.text.clone()) })
            }
            ValueKind::String => {
                for r in gdt_refs(&v.text) {
                    out.push(GdtBinding { field: r.field, default: r.default.map(|d| d.trim().to_owned()) });
                }
            }
            ValueKind::Call if v.text != "Tweak" => v.args.iter().for_each(|a| walk(a, out)),
            _ => {}
        }
    }
    let mut result = Vec::new();
    for key in f.keys().iter().filter(|k| *k != "tweak") {
        for v in f.all(key) {
            walk(v, &mut result);
        }
    }
    for v in extra {
        walk(v, &mut result);
    }
    let mut distinct: Vec<GdtBinding> = Vec::new();
    for b in result {
        if !distinct.contains(&b) {
            distinct.push(b);
        }
    }
    distinct
}
