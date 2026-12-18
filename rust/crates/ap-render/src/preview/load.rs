//! One preview's load, on a worker thread (C# `ModelPreviewViewModel`, `MaterialPreviewViewModel` and
//! `AnimPreviewViewModel.RefreshAsync`): what to draw, its stats line, and when it can't be drawn, the message the
//! pane shows (AP-PREV-17 to -19, -25, -26, -43).
//!
//! When the ToolsGfx path fails, the C# fell back to an OpenGL approximation whose own checks gave the messages a user
//! sees ("Model file not found: …"). The port has no OpenGL viewport; it runs those checks to say the same thing, and
//! otherwise shows why the renderer couldn't draw it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Error;
use ap_render_data::animation::{AnimClip, AnimRig, AnimSkeleton};
use ap_render_data::assets::gdt::GdtLookup as _;
use ap_render_data::assets::math::Vec3;

use super::auto_lod::{self, Dragon};
use super::compose::{self, CancelFlag, Cancelled, PreviewData, ViewmodelChoice, model_options};
use super::files::{ANIM_EXTENSIONS, MODEL_EXTENSIONS, resolve_file};
use super::raw_anim;
use super::setup::{self, AssocSource, Association, Candidate, FpEvidence, SetupReport, WeaponPick};
use super::weapons::{LiveDefs, WeaponViewmodel};
use super::reuse::Prepared;
use crate::assets::pose::find_view_tag;
use crate::assets::shapes::PreviewShape;
use crate::assets::{ClipPose, ModelOptions, PreparedModel, PreviewPose as _, RigPose};

/// Why a preview shows no render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The line on the pane.
    pub error: String,
    /// Why the renderer couldn't draw it (the fallback chip's tooltip), when it tried.
    pub reason: Option<String>,
}

impl Failure {
    fn plain(error: impl Into<String>) -> Failure {
        Failure { error: error.into(), reason: None }
    }
}

/// A load's result: what to draw, nothing (superseded), or why not.
pub enum Outcome<T> {
    Ready(T),
    Failed(Failure),
    Cancelled,
}

/// "Could not parse <file>." (AP-PREV-19, -26): the file is there but nothing could be read from it.
pub fn parse_failure(path: &Path) -> String {
    format!("Could not parse {}.", file_name(path))
}

/// What an anim on a model with no geometry says (AP-PREV-26): the skeleton animates nothing to look at.
pub fn skeleton_only(file: &str) -> String {
    format!("{file} is a skeleton without geometry: set previewModel to see the animation on viewhands.")
}

/// Whether nothing the load drew has geometry.
fn no_geometry(primary: &PreparedModel, attached: &[Arc<PreparedModel>]) -> bool {
    let has = |m: &PreparedModel| m.lods.iter().any(|l| !l.surfaces.is_empty());
    !has(primary) && !attached.iter().any(|a| has(a))
}

fn is_cancelled(e: &Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

fn reason_of(e: &Error) -> String {
    format!("{e:#}")
}

/// Every material undrawable: the renderer has nothing to show (AP-PREV-43).
fn undrawable(p: &PreparedModel) -> Option<String> {
    (!p.materials.is_empty() && p.materials.values().all(Option::is_none))
        .then(|| format!("no material could be built: {}", p.warnings.first().cloned().unwrap_or_default()))
}

/// A model or material ready to draw.
pub struct ModelReady {
    pub prepared: Prepared,
}

/// An xmodel (`model_file` is its model-file value, inherited, raw), with APE's autogen caches for its auto LODs.
pub fn load_model(pd: &PreviewData, name: &str, model_file: &str) -> Outcome<ModelReady> {
    load_model_auto(pd, name, model_file, None, &|| {}, &CancelFlag::default()).0
}

/// [`load_model`] with the install's Dragon (AP-PREV-20): its auto LODs, made first when missing (`generating` is
/// called just before Dragon runs: the pane shows [`auto_lod::GENERATING_TEXT`]). The note is for the stats line once
/// the model is ready ("auto LODs by Dragon (<algo>)", or why Dragon couldn't make them and APE's are shown).
pub fn load_model_auto(
    pd: &PreviewData,
    name: &str,
    model_file: &str,
    dragon: Option<&Dragon>,
    generating: &dyn Fn(),
    cancel: &CancelFlag,
) -> (Outcome<ModelReady>, Option<String>) {
    if model_file.trim().is_empty() {
        return (Outcome::Failed(Failure::plain("No model filename set.")), None);
    }
    let Ok((algo, note)) = auto_lod::prepare_auto_lods(pd, name, dragon, generating, cancel) else { return (Outcome::Cancelled, None) };
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return (Outcome::Cancelled, None);
    }
    let options = ModelOptions { auto_lod: algo, ..model_options() };
    let outcome = match pd.prepare_model(name, &options) {
        Ok(p) => match undrawable(&p.model) {
            Some(reason) => Outcome::Failed(Failure { error: reason.clone(), reason: Some(reason) }),
            None => Outcome::Ready(ModelReady { prepared: p }),
        },
        Err(e) if is_cancelled(&e) => Outcome::Cancelled,
        Err(e) => {
            let reason = reason_of(&e);
            let root = &pd.data.install.root;
            let error = match resolve_file(root, &pd.data.install.model_export, model_file, &MODEL_EXTENSIONS) {
                None => format!("Model file not found: {}", model_file.replace("\\\\", "\\")),
                Some(path) => parse_failure(&path),
            };
            Outcome::Failed(Failure { error, reason: Some(reason) })
        }
    };
    (outcome, note)
}

/// A material on a preview shape.
pub fn load_material(pd: &PreviewData, name: &str, shape: PreviewShape) -> Outcome<ModelReady> {
    match pd.prepare_material(name, shape) {
        Ok(p) => match undrawable(&p.model) {
            Some(reason) => Outcome::Failed(Failure { error: reason.clone(), reason: Some(reason) }),
            None => Outcome::Ready(ModelReady { prepared: p }),
        },
        Err(e) if is_cancelled(&e) => Outcome::Cancelled,
        Err(e) => {
            let reason = reason_of(&e);
            Outcome::Failed(Failure { error: reason.clone(), reason: Some(reason) })
        }
    }
}

/// What an anim preview draws, ready for the render thread to pose: the models, the rig (or none for APE's own single
/// model in parity mode) and the clip.
pub struct AnimReady {
    pub primary: Prepared,
    pub attached: Vec<Arc<PreparedModel>>,
    pub rig: Option<AnimRig>,
    pub clip: Arc<dyn AnimClip>,
    /// The box the camera frames on (the posed bone boxes at t = 0), when there is one.
    pub framing: Option<(Vec3, Vec3)>,
    pub has_view_tag: bool,
    pub animated: bool,
    pub frames: i32,
    pub fps: f32,
    pub duration: f32,
    pub notetracks: Vec<(String, i32)>,
    pub stats: String,
    pub stats_tip: String,
    /// What the composition shows (the caption), `None` when it says nothing.
    pub caption: Option<String>,
    /// The hands and gun it drew, for the notes under empty boxes ("Drawing …").
    pub drawn_hands: Option<String>,
    pub drawn_gun: Option<String>,
    /// The viewhands drawn and where they came from (`None` for the anim's own `previewModel`, or no hands).
    pub hands: Option<(String, Option<String>)>,
    /// What is wrong with the composition (the one amber chip).
    pub problems: Vec<compose::SceneProblem>,
    /// How the composition was set up and why (`None` in parity mode).
    pub setup: Option<SetupReport>,
}

/// What the preview's setup asks of a composition: the weapon picked, the asset the clip was opened from, and the
/// editor's view of weapons and anims over the disk index.
#[derive(Clone, Debug, Default)]
pub struct SetupRequest {
    pub pick: WeaponPick,
    pub opener: Option<String>,
    pub live: Arc<LiveDefs>,
}

/// What an anim preview asks for.
pub struct AnimRequest<'a> {
    pub name: &'a str,
    /// The asset's values, inheritance resolved.
    pub fields: &'a HashMap<String, String>,
    /// The anim-file value (first anim-file property, else `filename`), raw.
    pub anim_file: &'a str,
    pub choice: &'a ViewmodelChoice,
    /// APE's own way: the clip on `previewModel` (else `model`), single model, no gun.
    pub parity: bool,
}

fn field<'a>(fields: &'a HashMap<String, String>, key: &str) -> &'a str {
    fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map_or("", |(_, v)| v.trim())
}

/// An xanim on what it plays on.
pub fn load_anim(pd: &PreviewData, req: &AnimRequest<'_>, cancel: &CancelFlag) -> Outcome<AnimReady> {
    load_anim_setup(pd, req, &SetupRequest::default(), cancel)
}

/// [`load_anim`] with the preview's setup.
pub fn load_anim_setup(pd: &PreviewData, req: &AnimRequest<'_>, setup: &SetupRequest, cancel: &CancelFlag) -> Outcome<AnimReady> {
    let root = pd.data.install.root.clone();
    let anim_path = if req.anim_file.trim().is_empty() {
        None
    } else {
        resolve_file(&root, &pd.data.install.xanim_export, req.anim_file, &ANIM_EXTENSIONS)
    };
    let built = if req.parity { parity(pd, req, anim_path.as_deref()) } else { composed(pd, req, setup, anim_path.as_deref(), cancel) };
    match built {
        Ok(ready) if no_geometry(&ready.primary.model, &ready.attached) => {
            let file = ["previewModel", "model"]
                .iter()
                .map(|k| field(req.fields, k))
                .filter(|v| !v.is_empty())
                .find_map(|v| resolve_file(&root, &pd.data.install.model_export, v, &MODEL_EXTENSIONS))
                .map_or_else(|| field(req.fields, "model").to_owned(), |p| file_name(&p));
            Outcome::Failed(Failure::plain(skeleton_only(&file)))
        }
        Ok(ready) => Outcome::Ready(ready),
        Err(e) if is_cancelled(&e) => Outcome::Cancelled,
        Err(e) => {
            let reason = reason_of(&e);
            Outcome::Failed(Failure { error: anim_problem(pd, req, anim_path.as_deref(), &reason).unwrap_or_else(|| reason.clone()), reason: Some(reason) })
        }
    }
}

/// The messages the C#'s fallback checks gave for an anim it couldn't draw (AP-PREV-26).
fn anim_problem(pd: &PreviewData, req: &AnimRequest<'_>, anim_path: Option<&Path>, reason: &str) -> Option<String> {
    if req.anim_file.trim().is_empty() {
        return Some("No animation filename set.".into());
    }
    let Some(anim_path) = anim_path else { return Some(format!("Animation file not found: {}", req.anim_file.replace("\\\\", "\\"))) };
    let candidates: Vec<&str> = ["previewModel", "model"].into_iter().map(|k| field(req.fields, k)).filter(|v| !v.is_empty()).collect();
    let Some(first) = candidates.first() else { return Some("Set previewModel (or model) to preview this animation.".into()) };
    let root = &pd.data.install.root;
    let me = &pd.data.install.model_export;
    let model = candidates.iter().find_map(|v| {
        resolve_file(root, me, v, &MODEL_EXTENSIONS).or_else(|| {
            let file = pd.data.gdt.find_typed(v, "xmodel")?.fields.get("filename").cloned().filter(|f| !f.trim().is_empty())?;
            resolve_file(root, me, &file, &MODEL_EXTENSIONS)
        })
    });
    let Some(model) = model else { return Some(format!("Model file not found: {}", first.replace("\\\\", "\\"))) };
    if raw_anim::load(anim_path).is_none_or(|a| a.frames.is_empty()) {
        return Some(parse_failure(anim_path));
    }
    // The model's file is there but the reader gave nothing (compose's "could not read <name>").
    reason.contains("could not read").then(|| parse_failure(&model))
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn tris(p: &PreparedModel) -> usize {
    if p.lods.is_empty() { 0 } else { p.triangle_count(0) }
}

fn finish(primary: Prepared, attached: Vec<Arc<PreparedModel>>, rig: Option<AnimRig>, clip: compose::PreviewClip, caption: Option<String>) -> AnimReady {
    // A pose made here (and dropped) answers what the UI needs before the render thread makes its own.
    let (framing, has_view_tag, matched, bones) = match &rig {
        Some(r) => {
            let mut pose = RigPose::new(primary.model.clone(), attached.clone(), clone_rig(r), clip.clip.clone());
            (pose.framing_bounds(), find_view_tag(r.skeleton()).is_some(), pose.matched_bones(), r.skeleton().bone_count())
        }
        None => {
            let mut pose = ClipPose::new(primary.model.clone(), clip.clip.clone());
            let bones = primary.model.lods.first().and_then(AnimSkeleton::from_gpu_mesh).map_or(0, |s| s.bone_count());
            (pose.framing_bounds(), pose.view_tag().is_some(), pose.matched_bones(), bones)
        }
    };
    let total = tris(&primary.model) + attached.iter().map(|a| tris(a)).sum::<usize>();
    let (stats, stats_tip) = stats_line(&clip, total, matched, bones);
    let frames = clip.clip.frame_count().max(1);
    let fps = if clip.clip.framerate() > 0.0 { clip.clip.framerate() } else { 30.0 };
    AnimReady {
        notetracks: clip.clip.notetracks().iter().map(|n| (n.name.clone(), i32::try_from(n.frame).unwrap_or(i32::MAX))).collect(),
        duration: clip.clip.duration(),
        primary,
        attached,
        rig,
        framing,
        has_view_tag,
        animated: matched > 0,
        frames,
        fps,
        stats,
        stats_tip,
        caption,
        drawn_hands: None,
        drawn_gun: None,
        hands: None,
        problems: Vec::new(),
        setup: None,
        clip: clip.clip,
    }
}

/// The rig again (it is rebuilt from its own parts: the render thread takes one, the framing pose another).
fn clone_rig(r: &AnimRig) -> AnimRig {
    AnimRig::build(r.skeleton(), &[])
}

/// "<origin>  ·  <file>  ·  N tris  ·  m/n bones animated" and its tooltip (AP-PREV-25).
fn stats_line(clip: &compose::PreviewClip, tris: usize, matched: usize, bones: usize) -> (String, String) {
    let n = |v: usize| {
        let s = v.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    };
    let bones_text = format!("{matched}/{} bones animated", bones.saturating_sub(1));
    let mut parts = vec![clip.description.clone()];
    if let Some(f) = &clip.file {
        parts.push(middle_trim(f, 34));
    }
    parts.push(format!("{} tris", n(tris)));
    parts.push(bones_text.clone());
    let mut tip = Vec::new();
    tip.extend(clip.detail.clone());
    tip.extend(clip.file.clone());
    tip.push(format!("{} triangles, {bones_text}", n(tris)));
    (parts.join("  ·  "), tip.join("\n"))
}

fn middle_trim(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max || max < 3 {
        return name.to_owned();
    }
    let tail = (max - 1) / 2;
    let head = max - 1 - tail;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

fn parity(pd: &PreviewData, req: &AnimRequest<'_>, anim_path: Option<&Path>) -> anyhow::Result<AnimReady> {
    let model = compose::prepare_anim_model(pd, req.name, req.fields)?;
    let clip = compose::load_clip(pd, req.name, req.fields, anim_path)?;
    Ok(finish(model, Vec::new(), None, clip, Some(PARITY_CAPTION.into())))
}

/// The caption in parity mode.
pub const PARITY_CAPTION: &str = "Evaluated exactly like APE, on the preview model only (APEX_PREVIEW_ANIM_PARITY)";

/// The weapon plan for an association: the chosen weapon, a tie for the rig fit to break, or none.
fn plan_of(assoc: &Association) -> compose::WeaponPlan {
    match assoc {
        Association::Chosen { candidate, .. } => compose::WeaponPlan::Use(candidate.vm.clone()),
        Association::Tie { groups, .. } => compose::WeaponPlan::Tie(groups.iter().map(|g| g.lead().vm.clone()).collect()),
        Association::Nothing { .. } => compose::WeaponPlan::Nothing,
    }
}

/// The association for `setup` over the merged index.
fn associate(pd: &PreviewData, req: &AnimRequest<'_>, setup: &SetupRequest) -> (Association, Vec<Candidate>) {
    let source = pd.data.install.root.join("source_data");
    let model_file = field(req.fields, "model");
    let candidates = pd.weapons.candidates(&source, req.name, Some(model_file), &setup.live);
    let explicit = match &setup.pick {
        WeaponPick::Weapon(name) => pd.weapons.weapon(&source, name, &setup.live).map(|w| Candidate {
            vm: WeaponViewmodel { via: format!("{} (chosen)", w.name), ..w.vm },
            source: AssocSource::Explicit,
            fields: Vec::new(),
            clip: req.name.to_owned(),
        }),
        _ => None,
    };
    (setup::associate(&setup.pick, explicit, setup.opener.as_deref(), &candidates), candidates)
}

/// What the setup flyout shows, from the association and the composed scene.
fn report(pd: &PreviewData, req: &AnimRequest<'_>, setup: &SetupRequest, assoc: &Association, candidates: &[Candidate], scene: &compose::ViewmodelScene, has_view_tag: bool) -> SetupReport {
    // The weapon used: the association's, or the one whose gun alone broke a tie.
    let weapon: Option<(String, AssocSource)> = match assoc {
        Association::Chosen { candidate, .. } => Some((candidate.vm.weapon.clone(), candidate.source)),
        Association::Tie { groups, .. } => scene.weapon.as_ref().and_then(|w| {
            groups.iter().find(|g| g.lead().vm.weapon.eq_ignore_ascii_case(w)).map(|g| (w.clone(), g.lead().source))
        }),
        Association::Nothing { .. } => None,
    };
    let tie = match assoc {
        Association::Tie { groups, .. } if weapon.is_none() => groups.iter().map(|g| (g.title(), g.lead().because())).collect(),
        _ => Vec::new(),
    };
    let alike = match assoc {
        Association::Chosen { alike, .. } => alike.clone(),
        _ => Vec::new(),
    };
    let weapon_reason = match (&scene.tie_note, assoc) {
        (Some(note), Association::Tie { .. }) => note.clone(),
        _ => assoc.reason().to_owned(),
    };
    let mut mismatch = Vec::new();
    if let (Some((w, _)), Some((gun, via))) = (&weapon, &scene.gun)
        && let Some(c) = candidates.iter().find(|c| c.vm.weapon.eq_ignore_ascii_case(w))
        && !c.vm.gun_model.eq_ignore_ascii_case(gun)
    {
        mismatch.push(format!("The gun drawn, {gun} ({via}), isn't {w}'s gunModel {}", c.vm.gun_model));
    }
    if scene.hands.is_some() && !scene.hands_fit {
        mismatch.push("The viewhands drawn don't sit on the anim skeleton".to_owned());
    }
    let source = pd.data.install.root.join("source_data");
    let model_file = field(req.fields, "model");
    let mut compatible: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, why: String| {
        if !name.trim().is_empty() && !compatible.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            compatible.push((name.trim().to_owned(), why));
        }
    };
    for t in &scene.hands_trail {
        if matches!(t.outcome, setup::HandsOutcome::Used | setup::HandsOutcome::NotReached) {
            add(&t.name, t.via.clone());
        }
    }
    for h in pd.weapons.hands_on(&source, Some(model_file), &setup.live) {
        let why = if h.anims == 1 { "previewModel of an anim on this skeleton".to_owned() } else { format!("previewModel of {} anims on this skeleton", h.anims) };
        add(&h.model, why);
    }
    for c in candidates {
        if let Some(h) = &c.vm.hands {
            add(h, format!("handModel of {}", c.vm.weapon));
        }
    }
    SetupReport {
        evidence: FpEvidence { has_view_tag, weapon: weapon.as_ref().map(|(_, s)| *s), hands_fit: scene.hands_fit, vm_name: setup::vm_name(req.name) },
        weapon,
        weapon_reason,
        alike,
        tie,
        candidates: candidates.iter().map(|c| (c.vm.weapon.clone(), c.because())).collect(),
        gun: scene.gun.clone(),
        hands: scene.hands.clone().map(|h| (h, scene.hands_via.clone().unwrap_or_else(|| "previewModel".into()))),
        hands_trail: scene.hands_trail.clone(),
        compatible_hands: compatible,
        mismatch,
    }
}

fn composed(pd: &PreviewData, req: &AnimRequest<'_>, setup: &SetupRequest, anim_path: Option<&Path>, cancel: &CancelFlag) -> anyhow::Result<AnimReady> {
    let (assoc, candidates) = associate(pd, req, setup);
    // The sibling vote with the editor's view of the anims on this skeleton.
    let mut choice = req.choice.clone();
    let source = pd.data.install.root.join("source_data");
    choice.sibling_hands = pd.weapons.hands_on(&source, Some(field(req.fields, "model")), &setup.live).into_iter().next().map(|h| (h.model, h.anims));
    let scene = compose::prepare_viewmodel_planned(pd, req.name, req.fields, &choice, anim_path, plan_of(&assoc), cancel)?;
    let caption = (!scene.description.is_empty()).then(|| scene.description.clone());
    let drawn_hands = scene.hands.as_ref().map(|h| match scene.hands_via.as_deref() {
        Some(via) if via != "chosen" => format!("Drawing {h}, {via}"),
        _ => format!("Drawing {h}"),
    });
    let drawn_gun = scene.gun.as_ref().map(|(g, _)| format!("Drawing {g}"));
    let attached = scene.attached.iter().map(|p| p.model.clone()).collect();
    let has_view_tag = find_view_tag(scene.rig.skeleton()).is_some();
    let setup_report = report(pd, req, setup, &assoc, &candidates, &scene, has_view_tag);
    let mut ready = finish(scene.primary.clone(), attached, Some(scene.rig), scene.clip.clone(), caption);
    ready.drawn_hands = drawn_hands;
    ready.drawn_gun = drawn_gun;
    ready.hands = scene.hands.clone().map(|h| (h, scene.hands_via.clone()));
    ready.problems = scene.problems.clone();
    ready.setup = Some(setup_report);
    Ok(ready)
}

/// The paths a load reads its anim from, for a caller that wants to show it (tests).
pub fn anim_file(pd: &PreviewData, raw: &str) -> Option<PathBuf> {
    resolve_file(&pd.data.install.root, &pd.data.install.xanim_export, raw, &ANIM_EXTENSIONS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_25_middle_trim_matches_the_pane() {
        assert_eq!(middle_trim("vm_ar_an94_reload_fast_empty_long.xanim_bin", 34), "vm_ar_an94_reload…y_long.xanim_bin");
    }
}
