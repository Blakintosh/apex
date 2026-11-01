//! What an asset's preview draws, prepared on a worker thread (C# `ToolsGfxPreviewService.PrepareModel`,
//! `PreviewShapes`, `AnimPreviewSource`, AP-PREV-13, AP-PREV-19, AP-PREV-21 to AP-PREV-23): an xmodel, a material on
//! one of APE's preview shapes, and an xanim on the viewmodel it plays on — the anim evaluated once on a rig that merges its own
//! skeleton with every drawn model (hands, gun, the gun's attachments), each skinned from it by bone name — or, in
//! parity mode, exactly as APE plays it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow, bail};
use ap_render_data::animation::{AnimClip, AnimRig, AnimRigMember, AnimSkeleton, WorldSpaceRoot, XAnimClip, XAnimType};
use ap_render_data::assets::gdt::GdtLookup;
use ap_render_data::assets::{CacheMatch, GpuMesh, Lz4Files, ModelCacheLocator, ToolsGfxBackend, XAnimData, XAnimQuery};
use ap_render_data::assets::xmesh::XMeshData;
use ap_render_data::conversion::xmodel::convert_skeleton;
use ap_render_data::hashing::XModelLodParameters;

use super::lookup::OverlayLookup;
use super::raw_anim::{self, RawAnim};
use super::reuse::{Prepared, PreparedCache};
use super::weapons::{WeaponLookup, WeaponViewmodel};
use crate::assets::shapes::{PreviewShape, preview_sphere};
use crate::assets::{ModelOptions, prepare_meshes, prepare_model, prepare_shape};
use crate::data::RenderData;

/// A load that was superseded: the caller drops it without a word.
#[derive(Debug, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

/// Everything a preparation needs, shared by every preview of the install.
#[derive(Clone)]
pub struct PreviewData {
    pub data: Arc<RenderData>,
    pub lookup: OverlayLookup,
    pub cache: Arc<PreparedCache>,
    pub weapons: Arc<WeaponLookup>,
}

/// Set when the load that owns it is superseded.
pub type CancelFlag = Arc<AtomicBool>;

fn check(cancel: &CancelFlag) -> Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(Cancelled.into()) } else { Ok(()) }
}

/// The options every model preview prepares with.
pub fn model_options() -> ModelOptions {
    ModelOptions { skip_broken_materials: true, ..ModelOptions::default() }
}

/// The options a material's sphere prepares with (AP-PREV-13).
pub fn material_options() -> ModelOptions {
    ModelOptions { skip_broken_materials: true, decal_underlay: true, ..ModelOptions::default() }
}

impl PreviewData {
    /// An xmodel through the prepared-model cache (key `xmodel|<name>`).
    pub fn prepare_model(&self, xmodel: &str, options: &ModelOptions) -> Result<Prepared> {
        self.cache.reuse(&self.data, &self.lookup, &format!("xmodel|{xmodel}"), options, &[], || prepare_model(&self.data, xmodel, options))
    }

    /// A material on a preview shape (key `material|<name>`, then `|<shape xmodel>` for any but the sphere).
    pub fn prepare_material(&self, material: &str, shape: PreviewShape) -> Result<Prepared> {
        let options = material_options();
        let key = match shape.xmodel() {
            None => format!("material|{material}"),
            Some(xmodel) => format!("material|{material}|{xmodel}"),
        };
        self.cache.reuse(&self.data, &self.lookup, &key, &options, &[], || match shape.xmodel() {
            None => prepare_meshes(&self.data, material, vec![preview_sphere(material)], None, &options),
            Some(xmodel) => prepare_shape(&self.data, material, xmodel, &options),
        })
    }

    /// An xmodel export drawn on its own (its xmesh through the GDT materials it names), reused while unchanged.
    fn prepare_model_file(&self, bin: &Path, options: &ModelOptions, mesh: impl FnOnce() -> Result<XMeshData>) -> Result<Prepared> {
        let key = format!("file|{}", bin.display());
        self.cache.reuse(&self.data, &self.lookup, &key, options, &[bin.to_path_buf()], || {
            let name = ModelCacheLocator::<ToolsGfxBackend>::xmodel_name(bin);
            let gpu = GpuMesh::from_xmesh(&mesh()?)?;
            prepare_meshes(&self.data, &name, vec![gpu], None, options)
        })
    }

    fn source_data(&self) -> PathBuf {
        self.data.install.root.join("source_data")
    }
}

/// The xmesh of an xanim's `model` file: its cache (APE's or converted by Apex) or, for a bones-only file such as a
/// `*_skeleton.xmodel_bin` (no surfaces, so never cached), its skeleton converted in memory.
pub fn load_model_file(data: &RenderData, xmodel_bin: &Path) -> Result<XMeshData> {
    if let Some(loc) = data.models.find_xmesh(xmodel_bin, &XModelLodParameters::default(), 100, None) {
        return Ok(match &loc.payload {
            Some(p) => XMeshData::parse(p, &loc.path.to_string_lossy())?,
            None => XMeshData::load(&loc.path, &Lz4Files)?,
        });
    }
    let name = xmodel_bin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !xmodel_bin.is_file() {
        bail!("model file not found: {name}");
    }
    let bytes = convert_skeleton(xmodel_bin, XModelLodParameters::default()).map_err(|e| anyhow!("could not read {name}: {e}"))?;
    XMeshData::parse(&bytes, &xmodel_bin.to_string_lossy()).map_err(|e| anyhow!("could not read {name}: {e}"))
}

fn field<'a>(fields: &'a HashMap<String, String>, key: &str) -> &'a str {
    fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map_or("", |(_, v)| v.trim())
}

fn is_set(v: &str) -> bool {
    let v = v.trim();
    !v.is_empty() && v != "0"
}

/// Where an anim's clip came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipOrigin {
    /// APE's xanim cache for (anim, GDT model): exactly what APE evaluates.
    Cache,
    /// The export file mapped onto the rig's bones by name.
    RawExport,
}

/// A clip and where its motion came from: in a few words (the stats line leads with it), the file, and a sentence
/// (the line's tooltip).
#[derive(Clone)]
pub struct PreviewClip {
    pub clip: Arc<dyn AnimClip>,
    pub origin: ClipOrigin,
    pub description: String,
    pub file: Option<String>,
    pub detail: Option<String>,
}

/// What the user chose for a viewmodel preview (`None`: found from the GDTs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewmodelChoice {
    /// The viewhands drawn when the anim has no `previewModel`.
    pub hands: Option<String>,
    /// The view gun replacing the found one; `none` hides it.
    pub gun: Option<String>,
    /// The hands last chosen this session: the last place hands are looked for.
    pub last_hands: Option<String>,
    /// The user's default viewhands (the Preview settings): drawn when the anim, the box and the session name none.
    pub default_hands: Option<String>,
    /// Whether the default comes before the weapon's `handModel` (on) or after it (off).
    pub prefer_default: bool,
}

/// What kind of trouble a viewmodel part is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// Its joints sit off the anim skeleton.
    Fit,
    /// It couldn't be loaded or drawn.
    Draw,
}

/// Something wrong with the composition that the user can see (the preview's one amber chip), as a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneProblem {
    pub kind: ProblemKind,
    /// "hands", "gun" or "attachment".
    pub part: String,
    pub text: String,
}

/// The chip's words and its tooltip for `problems` ("1 fit issue", "hands couldn't load"); `None` without any.
pub fn problem_chip(problems: &[SceneProblem]) -> Option<(String, String)> {
    let first = problems.first()?;
    let n = problems.len();
    let fits = problems.iter().filter(|p| p.kind == ProblemKind::Fit).count();
    let label = match (n, first.kind) {
        (1, ProblemKind::Fit) => "1 fit issue".to_owned(),
        (1, ProblemKind::Draw) => format!("{} couldn't load", first.part),
        _ if fits == n => format!("{n} fit issues"),
        _ if fits == 0 => format!("{n} parts couldn't load"),
        _ => format!("{n} issues"),
    };
    Some((label, problems.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")))
}

fn draw_problem(part: &str, name: &str) -> SceneProblem {
    SceneProblem { kind: ProblemKind::Draw, part: part.to_owned(), text: format!("The {part} {name} couldn't be loaded or drawn.") }
}

fn fit_problem(part: &str, name: &str, via: &str, d: f32, bone: &str) -> SceneProblem {
    SceneProblem {
        kind: ProblemKind::Fit,
        part: part.to_owned(),
        text: format!("The {part} {name} ({via}) has joints off the anim skeleton by up to {d:.1} in ({bone})."),
    }
}

/// A composed viewmodel.
pub struct ViewmodelScene {
    pub primary: Prepared,
    pub attached: Vec<Prepared>,
    pub rig: AnimRig,
    pub clip: PreviewClip,
    /// What it shows and where each part came from (the caption).
    pub description: String,
    /// The viewhands drawn, and where they came from (`None` for the anim's own `previewModel`).
    pub hands: Option<String>,
    pub hands_via: Option<String>,
    /// What is wrong with the picture, if anything.
    pub problems: Vec<SceneProblem>,
}

/// Largest distance (inches) a joint of an inferred model may sit from the anim skeleton's joint of the same name.
const FIT_TOLERANCE: f32 = 0.5;

fn skeleton_of(p: &Prepared) -> Option<AnimSkeleton> {
    p.model.lods.first().and_then(AnimSkeleton::from_gpu_mesh)
}

/// The model APE plays an anim on (parity mode): its `previewModel` xmodel, else its `model` file.
pub fn prepare_anim_model(pd: &PreviewData, anim: &str, fields: &HashMap<String, String>) -> Result<Prepared> {
    let options = model_options();
    let preview_model = field(fields, "previewModel");
    if !preview_model.is_empty() && pd.data.gdt.find_typed(preview_model, "xmodel").is_some() {
        return pd.prepare_model(preview_model, &options);
    }
    let model_file = field(fields, "model");
    if model_file.is_empty() {
        bail!("{anim}: set previewModel (or model) to preview this animation");
    }
    let bin = pd.data.models.resolve_model_export_path(model_file);
    let data = pd.data.clone();
    let mesh_bin = bin.clone();
    pd.prepare_model_file(&bin, &options, move || load_model_file(&data, &mesh_bin))
}

fn try_prepare(pd: &PreviewData, xmodel: &str, notes: &mut Vec<String>) -> Option<Prepared> {
    match pd.prepare_model(xmodel, &model_options()) {
        Ok(p) => Some(p),
        Err(_) => {
            // The caption is user-facing: say what is missing.
            notes.push(format!("{xmodel} could not be drawn"));
            None
        }
    }
}

/// The inferred places hands are looked for, in order (AP-PREV-22): the user's default and the weapon's `handModel`
/// (the default first when `prefer_default`), then the `previewModel` most sibling anims name, then the hands last
/// chosen this session. Each is `(xmodel, where it came from)`.
fn hand_candidates(
    choice: &ViewmodelChoice,
    weapon_hands: Option<(String, String)>,
    siblings: impl FnOnce() -> Option<(String, String)>,
) -> Vec<(String, String)> {
    let named = |v: &Option<String>| v.as_deref().map(str::trim).filter(|h| !h.is_empty()).map(str::to_owned);
    let default = named(&choice.default_hands).map(|h| (h, "your default".to_owned()));
    let (first, second) = if choice.prefer_default { (default, weapon_hands) } else { (weapon_hands, default) };
    let mut out: Vec<(String, String)> = Vec::new();
    out.extend(first);
    out.extend(second);
    out.extend(siblings());
    out.extend(named(&choice.last_hands).map(|h| (h, "last chosen".to_owned())));
    out
}

#[allow(clippy::too_many_arguments, reason = "C#'s ChooseHands takes the same eight: what the anim, the user and the weapon say")]
/// The viewhands an anim plays on: its `previewModel`, else the ones chosen, else (inferred, so a first-person anim
/// never shows a floating gun) the user's default and the weapon's `handModel` (see [`hand_candidates`]), the
/// `previewModel` most sibling anims name, or the hands last chosen this session: the first whose joints fit the
/// anim's skeleton, else the first that can be drawn at all (with its fit warning), as for the gun.
fn choose_hands(
    pd: &PreviewData,
    fields: &HashMap<String, String>,
    choice: &ViewmodelChoice,
    weapon: Option<&WeaponViewmodel>,
    model_file: &str,
    anim_skeleton: Option<&AnimSkeleton>,
    notes: &mut Vec<String>,
    problems: &mut Vec<SceneProblem>,
    cancel: &CancelFlag,
) -> Result<(String, Option<Prepared>, Option<String>)> {
    let preview_model = field(fields, "previewModel");
    if !preview_model.is_empty() && pd.data.gdt.find_typed(preview_model, "xmodel").is_some() {
        return Ok((preview_model.to_owned(), Some(pd.prepare_model(preview_model, &model_options())?), None));
    }
    if let Some(chosen) = choice.hands.as_deref().map(str::trim).filter(|h| !h.is_empty())
        && pd.data.gdt.find_typed(chosen, "xmodel").is_some()
    {
        match try_prepare(pd, chosen, notes) {
            Some(m) => return Ok((chosen.to_owned(), Some(m), Some("chosen".into()))),
            None => problems.push(draw_problem("hands", chosen)),
        }
    }
    let weapon_hands = weapon
        .and_then(|w| w.hands.as_deref().filter(|h| !h.is_empty()).map(|h| (h.to_owned(), format!("handModel of {}", w.weapon))));
    let candidates = hand_candidates(choice, weapon_hands, || {
        pd.weapons.common_hands(&pd.source_data(), Some(model_file)).map(|s| {
            let via = if s.anims == 1 {
                "previewModel of an anim on this skeleton".to_owned()
            } else {
                format!("previewModel of {} anims on this skeleton", s.anims)
            };
            (s.model, via)
        })
    });
    let mut tried: Vec<String> = Vec::new();
    // What went wrong with a candidate is said only when no candidate ends up drawn.
    let mut pending: Vec<SceneProblem> = Vec::new();
    // The first hands that can be drawn but don't fit: drawn when none fits, as the gun's are (`choose_gun`), so a
    // default the user named shows (with its fit warning) rather than nothing.
    let mut misfit: Option<(String, Prepared, String)> = None;
    for (name, via) in candidates {
        check(cancel)?;
        if tried.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            continue;
        }
        tried.push(name.clone());
        if pd.data.gdt.find_typed(&name, "xmodel").is_none() {
            continue;
        }
        let Some(model) = try_prepare(pd, &name, notes) else {
            pending.push(draw_problem("hands", &name));
            continue;
        };
        let Some(anim_sk) = anim_skeleton else { return Ok((name, Some(model), Some(via))) };
        if model.model.lods.is_empty() {
            return Ok((name, Some(model), Some(via)));
        }
        let off = skeleton_of(&model).and_then(|sk| AnimRig::bind_mismatch(anim_sk, &sk));
        match off {
            Some((d, _)) if d <= FIT_TOLERANCE => return Ok((name, Some(model), Some(via))),
            // A model sharing no joints with the anim isn't hands at all: passed over without a word.
            Some((d, bone)) => {
                let why = format!("joints off the anim skeleton by up to {d:.1} in ({bone})");
                notes.push(format!("{name} ({via}) skipped: {why}"));
                pending.push(fit_problem("hands", &name, &via, d, &bone));
                if misfit.is_none() {
                    misfit = Some((name, model, format!("{via}; {why}")));
                }
            }
            None => {}
        }
    }
    problems.extend(pending);
    Ok(match misfit {
        Some((name, model, via)) => (name, Some(model), Some(via)),
        None => (String::new(), None, None),
    })
}

/// The first candidate that can be drawn and fits the anim skeleton, else the first that can be drawn at all.
fn choose_gun(
    pd: &PreviewData,
    candidates: &[(String, String)],
    anim_skeleton: Option<&AnimSkeleton>,
    notes: &mut Vec<String>,
    problems: &mut Vec<SceneProblem>,
) -> Option<(String, Prepared, String)> {
    let mut misfits: Vec<(String, Prepared, String, String, SceneProblem)> = Vec::new();
    let mut undrawn: Vec<SceneProblem> = Vec::new();
    for (gun, via) in candidates {
        if gun.eq_ignore_ascii_case("none") {
            return None;
        }
        let Some(model) = try_prepare(pd, gun, notes) else {
            undrawn.push(draw_problem("gun", gun));
            continue;
        };
        let off = if via == "chosen" || model.model.lods.is_empty() {
            None
        } else {
            anim_skeleton.zip(skeleton_of(&model)).and_then(|(a, sk)| AnimRig::bind_mismatch(a, &sk))
        };
        match off {
            Some((d, bone)) if d > FIT_TOLERANCE => {
                let why = format!("joints off the anim skeleton by up to {d:.1} in ({bone})");
                misfits.push((gun.clone(), model, via.clone(), why, fit_problem("gun", gun, via, d, &bone)));
            }
            _ => {
                for (g, _, v, why, _) in &misfits {
                    notes.push(format!("{g} ({v}) skipped: {why}"));
                }
                return Some((gun.clone(), model, via.clone()));
            }
        }
    }
    let Some((g, m, v, why, problem)) = misfits.into_iter().next() else {
        problems.extend(undrawn);
        return None;
    };
    problems.push(problem);
    Some((g, m, format!("{v}; {why}")))
}

/// The anim's viewmodel (AP-PREV-22): hands (or the anim's own model), gun, attachments, the rig and the authored clip.
/// `weapon` is the weapon the anim plays for when the caller knows it; otherwise it is looked up.
#[allow(clippy::too_many_lines)]
pub fn prepare_viewmodel(
    pd: &PreviewData,
    anim: &str,
    fields: &HashMap<String, String>,
    choice: &ViewmodelChoice,
    raw_anim_path: Option<&Path>,
    weapon: Option<WeaponViewmodel>,
    cancel: &CancelFlag,
) -> Result<ViewmodelScene> {
    let mut notes: Vec<String> = Vec::new();
    let mut problems: Vec<SceneProblem> = Vec::new();
    let model_file = field(fields, "model").to_owned();
    let (anim_bin, anim_mesh) = if model_file.is_empty() {
        (None, None)
    } else {
        let bin = pd.data.models.resolve_model_export_path(&model_file);
        let mesh = load_model_file(&pd.data, &bin)?;
        (Some(bin), Some(mesh))
    };
    check(cancel)?;
    let mut base_skeleton: Option<Arc<AnimSkeleton>> = anim_mesh.as_ref().and_then(AnimSkeleton::from_xmesh).map(Arc::new);
    let for_weapon = weapon.clone();
    let weapon = weapon.or_else(|| pd.weapons.find(&pd.source_data(), anim, Some(&model_file)));
    check(cancel)?;

    let (mut hands, hands_model, hands_via) =
        choose_hands(pd, fields, choice, weapon.as_ref(), &model_file, base_skeleton.as_deref(), &mut notes, &mut problems, cancel)?;
    let primary = match (&hands_model, anim_mesh) {
        (Some(m), _) => {
            notes.insert(0, match &hands_via {
                None => format!("hands {hands}"),
                Some(via) => format!("hands {hands} ({via})"),
            });
            m.clone()
        }
        (None, Some(mesh)) => {
            hands.clear();
            let bin = anim_bin.clone().context("no model file")?;
            pd.prepare_model_file(&bin, &model_options(), move || Ok(mesh))?
        }
        (None, None) => bail!("{anim}: set previewModel (or model) to preview this animation"),
    };
    check(cancel)?;

    // The view gun: chosen, else previewAttachModel, else the weapon that plays this anim.
    let mut candidates: Vec<(String, String)> = Vec::new();
    match choice.gun.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        Some(chosen) => candidates.push((chosen.to_owned(), "chosen".into())),
        None => {
            let attach = field(fields, "previewAttachModel");
            if !attach.is_empty() {
                candidates.push((attach.to_owned(), "previewAttachModel".into()));
            }
            let primary_has_geometry = primary.model.lods.iter().any(|l| !l.surfaces.is_empty());
            if let Some(w) = &weapon
                && (!hands.is_empty() || !primary_has_geometry)
                && !candidates.iter().any(|(m, _)| m.eq_ignore_ascii_case(&w.gun_model))
            {
                candidates.push((w.gun_model.clone(), w.via.clone()));
            }
        }
    }
    let mut gun_tag = field(fields, "previewAlignParentTag").to_owned();
    if gun_tag.is_empty() {
        gun_tag = weapon.as_ref().map_or_else(|| "tag_weapon".to_owned(), |w| w.gun_tag.clone());
    }
    let mut members: Vec<(Prepared, Option<String>)> = Vec::new();
    if let Some((gun, gun_model, gun_via)) = choose_gun(pd, &candidates, base_skeleton.as_deref(), &mut notes, &mut problems) {
        members.push((gun_model, Some(gun_tag.clone())));
        let via = match &for_weapon {
            Some(f) if f.gun_model.eq_ignore_ascii_case(&gun) => f.via.clone(),
            _ => gun_via,
        };
        notes.push(format!("gun {gun} ({via})"));
        if let Some(w) = &weapon
            && w.gun_model.eq_ignore_ascii_case(&gun)
        {
            for a in &w.attachments {
                match try_prepare(pd, &a.model, &mut notes) {
                    Some(am) => {
                        members.push((am, Some(a.tag.clone())));
                        notes.push(format!("{} at {}", a.model, a.tag));
                    }
                    None => problems.push(draw_problem("attachment", &a.model)),
                }
            }
        }
    }
    check(cancel)?;

    // The rig: the anim skeleton first (the tracks' own hierarchy), then every drawn model's bones by name.
    let mut rig_members: Vec<AnimRigMember> = Vec::new();
    for (m, tag) in std::iter::once((&primary, None)).chain(members.iter().map(|(m, t)| (m, t.clone()))) {
        if let Some(sk) = skeleton_of(m) {
            rig_members.push(AnimRigMember { skeleton: Arc::new(sk), parent_tag: tag });
        }
    }
    if base_skeleton.is_none() {
        let first = rig_members.first().with_context(|| format!("{anim}: no skeleton to play the animation on"))?;
        base_skeleton = Some(first.skeleton.clone());
    }
    let base = base_skeleton.context("no skeleton")?;
    let rig = AnimRig::build(&base, &rig_members);
    let clip = load_authored_clip(pd, anim, fields, raw_anim_path)?;
    Ok(ViewmodelScene {
        primary,
        attached: members.into_iter().map(|(m, _)| m).collect(),
        rig,
        clip,
        description: notes.join(" · "),
        hands: hands_model.is_some().then_some(hands),
        hands_via: if hands_model.is_some() { hands_via } else { None },
        problems,
    })
}

fn raw_problem(raw: &RawAnim) -> String {
    raw.read_problem.as_ref().map(|p| format!(" ({p})")).unwrap_or_default()
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The anim as authored: `useBones = 0` anims (most viewmodel anims) play their export directly; `useBones = 1` and
/// additive anims keep the cache with APE's evaluation. Without an export the cache's translations are taken as full
/// local positions.
pub fn load_authored_clip(pd: &PreviewData, anim: &str, fields: &HashMap<String, String>, raw_anim_path: Option<&Path>) -> Result<PreviewClip> {
    let type_ = XAnimType::parse(Some(field(fields, "type"))).unwrap_or(XAnimType::Relative);
    let use_bones = is_set(field(fields, "useBones"));
    let looping = is_set(field(fields, "looping"));
    if !use_bones
        && type_ != XAnimType::Additive
        && let Some(path) = raw_anim_path.filter(|p| p.is_file())
        && let Some(raw) = raw_anim::load(path).filter(|r| !r.frames.is_empty())
    {
        let root = if type_.has_root_motion() {
            WorldSpaceRoot::Delta
        } else if type_ == XAnimType::Absolute {
            WorldSpaceRoot::Absolute
        } else {
            WorldSpaceRoot::Relative
        };
        return Ok(PreviewClip {
            clip: Arc::new(raw_anim::to_clip(&raw, looping, root)),
            origin: ClipOrigin::RawExport,
            description: format!("authored motion{}", raw_problem(&raw)),
            file: Some(file_name(path)),
            detail: Some("Apex plays the export file as it was authored: every part at its exported transform, matched to the rig by bone name.".into()),
        });
    }
    let (mut clip, cache) = load_clip_parts(pd, anim, fields, raw_anim_path)?;
    if !use_bones && type_ != XAnimType::Additive
        && let Some(x) = cache
    {
        clip.clip = Arc::new(XAnimClip::new(x.data().clone(), x.type_()).with_add_bind_translation(false));
        clip.detail = Some(format!(
            "{} Its translations are taken as full local positions, since there is no export file to read.",
            clip.detail.unwrap_or_default()
        ));
    }
    Ok(clip)
}

/// The clip: APE's cache when present (AP-PREV-25 origins), else the export file. Fails when neither is there.
pub fn load_clip(pd: &PreviewData, anim: &str, fields: &HashMap<String, String>, raw_anim_path: Option<&Path>) -> Result<PreviewClip> {
    load_clip_parts(pd, anim, fields, raw_anim_path).map(|(c, _)| c)
}

/// [`load_clip`], and the cache's clip itself when it came from the cache.
fn load_clip_parts(
    pd: &PreviewData,
    anim: &str,
    fields: &HashMap<String, String>,
    raw_anim_path: Option<&Path>,
) -> Result<(PreviewClip, Option<Arc<XAnimClip>>)> {
    let type_text = {
        let t = field(fields, "type");
        if t.is_empty() { "relative".to_owned() } else { t.to_owned() }
    };
    let type_ = XAnimType::parse(Some(&type_text)).unwrap_or(XAnimType::Relative);
    let looping = is_set(field(fields, "looping"));
    let use_bones = is_set(field(fields, "useBones"));
    let node = field(fields, "node").to_owned();
    let anim_file = field(fields, "filename");
    let model_file = field(fields, "model");
    if !model_file.is_empty() {
        let anim_bin = pd.data.models.resolve_xanim_export_path(anim_file);
        let model_bin = pd.data.models.resolve_model_export_path(model_file);
        let model_name = ModelCacheLocator::<ToolsGfxBackend>::xmodel_name(&model_bin);
        let query = XAnimQuery {
            anim_name: anim,
            anim_bin: &anim_bin,
            type_: &type_text,
            looping,
            use_bones,
            node: &node,
            model_name: &model_name,
            model_bin: &model_bin,
        };
        if let Some(loc) = pd.data.models.find_xanim(anim, &model_name, (!anim_file.is_empty()).then_some(&query)) {
            let xanim = match &loc.payload {
                Some(p) => XAnimData::parse(p, &loc.path.to_string_lossy())?,
                None => XAnimData::load(&loc.path, &Lz4Files)?,
            };
            let x = Arc::new(XAnimClip::new(Arc::new(xanim), type_));
            let clip: Arc<dyn AnimClip> = x.clone();
            let exact = loc.match_kind == CacheMatch::Exact;
            return Ok((PreviewClip {
                clip,
                origin: ClipOrigin::Cache,
                description: if exact { "xanim cache".into() } else { "xanim cache, older than the export".into() },
                file: Some(file_name(&loc.path)),
                detail: Some(if exact {
                    "Apex plays the converted xanim cache, exactly as APE evaluates it.".into()
                } else {
                    "The export file changed after this cache was converted. Apex plays the cache, so this is the motion as last converted.".into()
                }),
            }, Some(x)));
        }
    }
    let Some(path) = raw_anim_path.filter(|p| p.is_file()) else {
        bail!("no xanim cache for {anim} and no export file to fall back to");
    };
    let raw = raw_anim::load(path).filter(|r| !r.frames.is_empty()).with_context(|| format!("could not parse {}", file_name(path)))?;
    Ok((PreviewClip {
        clip: Arc::new(raw_anim::to_clip(&raw, looping, WorldSpaceRoot::Absolute)),
        origin: ClipOrigin::RawExport,
        description: format!("export file{}", raw_problem(&raw)),
        file: Some(file_name(path)),
        detail: Some(
            "There is no converted xanim cache for this anim, so Apex plays its export file, matching parts to the model's bones by name. \
             The converted pose can differ slightly."
                .into(),
        ),
    }, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_the_previews() {
        assert!(model_options().skip_broken_materials && !model_options().decal_underlay);
        assert!(material_options().skip_broken_materials && material_options().decal_underlay);
    }

    fn pair(name: &str, via: &str) -> Option<(String, String)> {
        Some((name.to_owned(), via.to_owned()))
    }

    fn names(v: &[(String, String)]) -> Vec<&str> {
        v.iter().map(|(n, _)| n.as_str()).collect()
    }

    #[test]
    fn hands_are_looked_for_in_the_order_the_switch_sets() {
        let mut choice = ViewmodelChoice {
            default_hands: Some("mine".into()),
            prefer_default: true,
            last_hands: Some("last".into()),
            ..ViewmodelChoice::default()
        };
        let weapon = || pair("gunhands", "handModel of w");
        let sib = || pair("sib", "previewModel of an anim on this skeleton");
        let on = hand_candidates(&choice, weapon(), sib);
        assert_eq!(names(&on), ["mine", "gunhands", "sib", "last"]);
        assert_eq!(on[0].1, "your default");
        choice.prefer_default = false;
        assert_eq!(names(&hand_candidates(&choice, weapon(), sib)), ["gunhands", "mine", "sib", "last"]);
    }

    #[test]
    fn a_missing_default_or_weapon_leaves_the_rest_in_order() {
        let choice = ViewmodelChoice { default_hands: Some("  ".into()), prefer_default: true, ..ViewmodelChoice::default() };
        assert_eq!(names(&hand_candidates(&choice, pair("gunhands", "handModel of w"), || None)), ["gunhands"]);
        let choice = ViewmodelChoice { default_hands: Some("mine".into()), ..ViewmodelChoice::default() };
        assert_eq!(names(&hand_candidates(&choice, None, || pair("sib", "x"))), ["mine", "sib"]);
        assert!(hand_candidates(&ViewmodelChoice::default(), None, || None).is_empty());
    }

    #[test]
    fn the_problem_chip_names_what_is_wrong() {
        let fit = |t: &str| SceneProblem { kind: ProblemKind::Fit, part: "gun".into(), text: t.into() };
        let draw = |p: &str| SceneProblem { kind: ProblemKind::Draw, part: p.into(), text: format!("{p} bad") };
        assert_eq!(problem_chip(&[]), None);
        assert_eq!(problem_chip(&[fit("a")]), Some(("1 fit issue".into(), "a".into())));
        assert_eq!(problem_chip(&[draw("hands")]).map(|c| c.0), Some("hands couldn't load".into()));
        assert_eq!(problem_chip(&[fit("a"), fit("b")]), Some(("2 fit issues".into(), "a\nb".into())));
        assert_eq!(problem_chip(&[draw("hands"), draw("gun")]).map(|c| c.0), Some("2 parts couldn't load".into()));
        assert_eq!(problem_chip(&[fit("a"), draw("gun")]).map(|c| c.0), Some("2 issues".into()));
    }

    #[test]
    fn fields_are_read_ignoring_case_and_trimmed() {
        let f: HashMap<String, String> = [("PreviewModel".to_owned(), " hands ".to_owned())].into();
        assert_eq!(field(&f, "previewModel"), "hands");
        assert!(is_set(" 1 ") && !is_set("0") && !is_set(""));
    }
}
