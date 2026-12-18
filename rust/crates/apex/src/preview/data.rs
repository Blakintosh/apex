//! The install's preview data, loaded once for every preview (C# `ToolsGfxPreviewService`, AP-PREV-43): the GDT
//! overlay of unsaved edits, the shader and image caches, the lighting states. Loaded off the UI thread the first time
//! a preview asks; a load that can't be drawn says why.

use std::path::PathBuf;
use std::sync::Arc;

use ap_gdt::edits::fold_key;
use ap_model::store::AssetStore;
use ap_render::data::{DataOptions, InstallPaths, RenderData};
use ap_render::environment::{Environment, Light};
use ap_render::preview::compose::PreviewData;
use ap_render::preview::lookup::OverlayLookup;
use ap_render::preview::reuse::PreparedCache;
use ap_render::preview::weapons::WeaponLookup;
use ap_render_data::assets::gdt::GdtEntry;
use ap_stock::{StockEvent, StockLibrary};

/// Everything a preview draws with.
#[derive(Clone)]
pub struct Ready {
    pub pd: PreviewData,
    pub env: Arc<Environment>,
}

/// The data, or why the renderer can't be used.
pub type Loaded = Result<Ready, String>;

/// The frame-rate cap of every preview (AP-RND-04): a drag asks for a frame per move and the render thread draws at most
/// this many a second.
pub const MAX_FPS: f64 = 120.0;

/// The chip on a preview the renderer couldn't draw (AP-PREV-43); the reason is its tooltip. 0.4.4 drew an OpenGL
/// approximation under it; the port has none, so the chip stands over the message.
pub const FALLBACK_CHIP: &str = "Approximate preview, without the game's shaders";

/// What the preview says once a viewport's renderer has failed to set up or draw (AP-PREV-44).
pub fn renderer_failed(reason: &str) -> String {
    format!("the preview renderer failed: {reason}")
}

/// What it says when a model's GPU copy couldn't be made (AP-PREV-44).
pub fn model_failed(reason: &str) -> String {
    format!("model could not be created on the GPU: {reason}")
}

/// What the preview says when the render thread has no device at all.
pub const UNAVAILABLE: &str = "3D preview unavailable";

/// Whether a failure reason means Direct3D interop itself is unavailable, for the whole process (AP-PREV-44): the
/// reason names interop, the compositor or the adapter.
pub fn marks_interop_unavailable(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    ["interop", "compositor", "adapter"].iter().any(|k| r.contains(k))
}

static INTEROP_UNAVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records a viewport failure: a reason that marks interop unavailable makes every later preview in this process fall
/// back without trying (AP-PREV-43). Returns whether it did.
pub fn note_failure(reason: &str) -> bool {
    note_into(&INTEROP_UNAVAILABLE, reason)
}

fn note_into(flag: &std::sync::atomic::AtomicBool, reason: &str) -> bool {
    let marks = marks_interop_unavailable(reason);
    if marks {
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    marks
}

/// Whether some viewport found interop unavailable.
pub fn interop_unavailable() -> bool {
    INTEROP_UNAVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// `loaded`, or the interop reason once some viewport found it unavailable.
pub fn gate(loaded: Loaded) -> Loaded {
    if interop_unavailable() { Err("D3D11 interop unavailable".to_owned()) } else { loaded }
}

/// What is wrong with a preview's viewport right now, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A lost device is being replaced: "recovering: <reason>". Nothing failed.
    Recovering(String),
    /// The preview can't draw: what it says, and why (the tooltip).
    Failed { message: String, reason: String },
}

/// What a poll of the viewport's state says (AP-RND-03, AP-PREV-44). A device loss is never reported as a model or
/// renderer failure; a host without a device is unavailable; a stopped viewport and a model that couldn't be made
/// say so in 0.4.4's words.
pub fn problem(recovering: Option<&str>, host_error: Option<&str>, view_error: Option<&str>, model_error: Option<&str>) -> Option<Problem> {
    if let Some(r) = recovering {
        return Some(Problem::Recovering(r.to_owned()));
    }
    if let Some(e) = host_error {
        return Some(Problem::Failed { message: UNAVAILABLE.to_owned(), reason: e.to_owned() });
    }
    if let Some(e) = view_error {
        return Some(Problem::Failed { message: renderer_failed(e), reason: e.to_owned() });
    }
    model_error.map(|e| Problem::Failed { message: model_failed(e), reason: e.to_owned() })
}

/// `APEX_PREVIEW_RENDERER=warp` (or 0.4.4's `gl`): the port has no OpenGL approximation (AP-PREV-45); the switch draws
/// with WARP, the software rasterizer, as a machine without a Direct3D 11 adapter does.
pub fn force_warp() -> bool {
    std::env::var("APEX_PREVIEW_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("warp") || v.eq_ignore_ascii_case("gl"))
}

/// How long the render device is kept once no preview exists (0.4.4's `SharedGfxDevices.IdleTimeout`, AP-RND-02): 5 minutes,
/// or `APEX_DEVICE_IDLE_MS` (tests).
pub fn device_idle() -> std::time::Duration {
    std::env::var("APEX_DEVICE_IDLE_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(std::time::Duration::from_secs(300), std::time::Duration::from_millis)
}

/// The pill a preview drawn by WARP shows, and its tooltip (AP-PREV-45): the renderer is the same, only slower.
pub fn software_note(warp: bool, adapter: &str) -> Option<(&'static str, String)> {
    warp.then(|| {
        (
            "Software rendering",
            format!("No Direct3D 11 graphics adapter could draw the preview, so Windows' software rasterizer ({adapter}) draws it: the same frame, slower."),
        )
    })
}

/// How many threads the scan ahead takes: on every core it held the window's own start up by 70 ms.
const AHEAD_THREADS: usize = 4;

/// Starts scanning the install's GDTs for the preview on a thread of its own, as soon as the install's own load is
/// done: the scan reads every `source_data` and `model_export` GDT (a quarter of a second on a full install), and
/// started here it is over about when the window is up rather than starting when the first preview asks. [`load`]
/// takes the lookup.
pub fn warm_ahead(root: PathBuf) {
    let lookup = OverlayLookup::for_install(&root);
    let scan = lookup.clone();
    let spawned = std::thread::Builder::new().name("apex-preview-gdts".into()).spawn(move || {
        // A panic is logged by the panic hook as background work's is; the load then scans for itself.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::chrome::crash::background(|| scan.warm_on(AHEAD_THREADS))));
        crate::clock::mark("preview data: GDTs scanned ahead");
    });
    if spawned.is_ok() {
        OverlayLookup::keep_ahead(&root, &lookup);
    }
}

/// Loads the data for the install at `root` (blocking: a background task). `host_error` is the viewport host's own
/// failure (no device, no composition), which makes the renderer unavailable for the whole process. `stock_root` is the
/// stock library's cache folder, so a stock asset's preview finds its helper-written caches (AP-PREV-02).
pub fn load(root: Option<PathBuf>, host_error: Option<String>, light: Light, stock_root: Option<PathBuf>) -> Loaded {
    if let Some(e) = host_error {
        return Err(format!("D3D11 interop unavailable: {e}"));
    }
    if interop_unavailable() {
        return Err("D3D11 interop unavailable".into());
    }
    let Some(root) = root else { return Err("BO3 install not available".into()) };
    if !InstallPaths::new(&root).is_available() {
        return Err("ToolsGfx shader cache / techsetdefs not found under share\\".into());
    }
    // The scan started when the install was found, when it was (this then waits for what is left of it).
    let lookup = OverlayLookup::take_ahead(&root).unwrap_or_else(|| OverlayLookup::for_install(&root));
    // Indexed here, on this background task, rather than at the first lookup of the first preview.
    lookup.warm();
    let data = RenderData::open(&root, DataOptions { lookup: Some(Box::new(lookup.clone())), stock_root, provisional_images: true, ..DataOptions::default() }).map_err(|e| format!("{e:#}"))?;
    let data = Arc::new(data);
    let env = Environment::load(data.clone()).map_err(|e| format!("preview lighting unavailable: {e:#}"))?;
    // The default state's skybox, so the first frame has it.
    let _ = env.sky(&light);
    Ok(Ready {
        pd: PreviewData { data, lookup, cache: Arc::new(PreparedCache::default()), weapons: Arc::new(WeaponLookup::default()) },
        env: Arc::new(env),
    })
}

/// Drops the data's image index whenever the stock helper writes preview caches (AP-DATA-82): a by-name lookup
/// would not see the new files otherwise. The listener holds the data weakly, so a load that is replaced is freed.
pub fn watch_stock_caches(library: &StockLibrary, data: &Arc<RenderData>) {
    let data = Arc::downgrade(data);
    library.subscribe(move |event| {
        if event == StockEvent::CachesChanged
            && let Some(data) = data.upgrade()
        {
            data.images.invalidate_index();
        }
    });
}

/// The overlay's entries: every asset the session changed or made, and the ones derived from them (their merged
/// values must see the change), with their own values.
pub fn overlay_entries(store: &AssetStore) -> Vec<GdtEntry> {
    let mut ids: Vec<_> = store.records().filter(|(_, r)| r.is_live() && (r.has_session_edits() || r.is_new())).map(|(id, _)| id).collect();
    ids.extend(store.changed_records());
    let mut i = 0;
    while i < ids.len() {
        let name = store.record(ids[i]).name().to_owned();
        for d in store.derivers_of(&name) {
            if !ids.contains(d) {
                ids.push(*d);
            }
        }
        i += 1;
    }
    let mut seen = std::collections::HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(*id))
        .filter(|id| store.record(*id).is_live())
        .map(|id| {
            let rec = store.record(id);
            GdtEntry {
                name: rec.name().to_owned(),
                gdf: rec.parent().is_none().then(|| format!("{}.gdf", rec.type_name())),
                parent: rec.parent().map(str::to_owned),
                fields: store.values(id).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect(),
                source_file: store.gdt(rec.gdt()).file_name().to_owned(),
            }
        })
        .collect()
}

/// A preview's view of its asset: every effective value as (folded key, key as written, value), by folded key.
pub type Snap = Vec<(String, String, String)>;

/// Every effective value of `id` (AP-PREV-04): the next change is read against it.
pub fn snapshot_all(store: &AssetStore, id: ap_model::record::RecordId) -> Snap {
    let mut out: Snap = store.effective_values(id).iter().map(|(k, v)| (fold_key(k).into_owned(), k.to_owned(), v.clone())).collect();
    out.sort();
    out
}

/// What a change to a preview's asset asks of the preview (AP-PREV-04).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing the preview reads.
    Nothing,
    /// Only notetrack keys: the timeline's markers are rebuilt and the anim and its pose are left.
    Notetracks,
    /// Reload once edits settle.
    Reload,
}

/// Reads a change of `old` to `new`. An edit in the editor changes one key, so a change to a key the preview depends on
/// reloads it, and one to a notetrack key only rebuilds the markers. A change to several other keys at once (a table
/// or compare edit, a disk reload, a revert) is an external one, which always reloads: nothing says which of its keys
/// the preview reads.
pub fn classify(old: &Snap, new: &Snap, is_note: impl Fn(&str) -> bool, depends: impl Fn(&str) -> bool) -> Change {
    let before: std::collections::HashMap<&str, &str> = old.iter().map(|(f, _, v)| (f.as_str(), v.as_str())).collect();
    let after: std::collections::HashMap<&str, &str> = new.iter().map(|(f, _, v)| (f.as_str(), v.as_str())).collect();
    let (mut notes, mut dependent, mut other) = (false, false, 0);
    for (folded, raw, value) in new {
        if before.get(folded.as_str()) != Some(&value.as_str()) {
            tally(raw, &is_note, &depends, &mut notes, &mut dependent, &mut other);
        }
    }
    for (folded, raw, _) in old {
        if !after.contains_key(folded.as_str()) {
            tally(raw, &is_note, &depends, &mut notes, &mut dependent, &mut other);
        }
    }
    if dependent || other >= 2 {
        Change::Reload
    } else if notes {
        Change::Notetracks
    } else {
        Change::Nothing
    }
}

fn tally(key: &str, is_note: &impl Fn(&str) -> bool, depends: &impl Fn(&str) -> bool, notes: &mut bool, dependent: &mut bool, other: &mut usize) {
    if is_note(key) {
        *notes = true;
    } else if depends(key) {
        *dependent = true;
    } else {
        *other += 1;
    }
}

/// A fingerprint of the renderable assets (images, materials, xmodels, xanims) this session changed or made, with their
/// values (AP-PREV-54): a locked preview reloads when it moves, whatever asset changed, since the locked one may be
/// built from it.
pub fn renderable_fingerprint(store: &AssetStore) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (id, rec) in store.records() {
        if !rec.is_live() || !(rec.has_session_edits() || rec.is_new()) || super::subjects::kind_of(rec.type_name(), true).is_none() {
            continue;
        }
        rec.name().hash(&mut hasher);
        for (k, v) in store.values(id).iter() {
            k.hash(&mut hasher);
            v.hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_assets::{id, root, store};
    use ap_model::record::Timestamp;

    fn snap(pairs: &[(&str, &str)]) -> Snap {
        let mut s: Snap = pairs.iter().map(|(k, v)| (k.to_ascii_lowercase(), (*k).to_owned(), (*v).to_owned())).collect();
        s.sort();
        s
    }

    fn rule(k: &str) -> bool {
        ["filename", "model"].contains(&k.to_ascii_lowercase().as_str())
    }

    #[test]
    fn ap_prev_04_a_dependency_edit_reloads_a_notetrack_edit_only_rebuilds_markers_and_others_do_nothing() {
        let note = |k: &str| k.to_ascii_lowercase().starts_with("note");
        let base = snap(&[("filename", "a"), ("note0action", "x"), ("looping", "1")]);
        assert_eq!(classify(&base, &base, note, rule), Change::Nothing);
        assert_eq!(classify(&base, &snap(&[("filename", "b"), ("note0action", "x"), ("looping", "1")]), note, rule), Change::Reload);
        assert_eq!(classify(&base, &snap(&[("filename", "a"), ("note0action", "y"), ("looping", "1")]), note, rule), Change::Notetracks);
        // One other key changing is an in-editor edit the preview doesn't read.
        assert_eq!(classify(&base, &snap(&[("filename", "a"), ("note0action", "x"), ("looping", "0")]), note, rule), Change::Nothing);
        // A key added is an edit too, a key removed likewise.
        assert_eq!(classify(&base, &snap(&[("filename", "a"), ("note0action", "x"), ("looping", "1"), ("note0frame", "3")]), note, rule), Change::Notetracks);
        assert_eq!(classify(&base, &snap(&[("filename", "a"), ("note0action", "x")]), note, rule), Change::Nothing);
    }

    #[test]
    fn ap_prev_04_a_change_to_several_keys_at_once_is_external_and_always_reloads() {
        let note = |_: &str| false;
        let base = snap(&[("filename", "a"), ("damage", "1"), ("range", "2")]);
        let external = snap(&[("filename", "a"), ("damage", "5"), ("range", "9")]);
        assert_eq!(classify(&base, &external, note, rule), Change::Reload);
        assert_eq!(classify(&base, &snap(&[("filename", "a")]), note, rule), Change::Reload, "two keys gone at once");
    }

    #[test]
    fn ap_prev_54_the_fingerprint_moves_with_a_session_edit_to_a_renderable_asset_only() {
        let blocks = [root("mdl", "xmodel", &[("filename", "a")]), root("gun", "bulletweapon", &[("damage", "1")])];
        let mut s = store(&blocks, &[]);
        let before = renderable_fingerprint(&s);
        s.set_value(id(&s, "gun"), "damage", Some("2"), false, Timestamp(1));
        assert_eq!(renderable_fingerprint(&s), before, "a weapon is no renderable asset");
        s.set_value(id(&s, "mdl"), "filename", Some("b"), false, Timestamp(2));
        let after = renderable_fingerprint(&s);
        assert_ne!(after, before);
        s.set_value(id(&s, "mdl"), "filename", Some("a"), false, Timestamp(3));
        assert_eq!(renderable_fingerprint(&s), before, "edited back, nothing is changed");
    }

    #[test]
    fn ap_prev_45_a_warp_preview_says_it_draws_in_software() {
        assert_eq!(software_note(false, "GPU"), None);
        let (label, tip) = software_note(true, "Microsoft Basic Render Driver").expect("note");
        assert_eq!(label, "Software rendering");
        assert!(tip.contains("Microsoft Basic Render Driver"));
    }

    #[test]
    fn ap_prev_44_a_reason_naming_interop_the_compositor_or_the_adapter_marks_interop_unavailable() {
        assert!(marks_interop_unavailable("CreateSwapChainForComposition failed: compositor lost"));
        assert!(marks_interop_unavailable("D3D11 interop unavailable: no device"));
        assert!(marks_interop_unavailable("No suitable Adapter"));
        assert!(!marks_interop_unavailable("model could not be created on the GPU: out of memory"));
        assert_eq!(renderer_failed("boom"), "the preview renderer failed: boom");
        assert_eq!(model_failed("out of memory"), "model could not be created on the GPU: out of memory");
    }

    #[test]
    fn ap_prev_44_the_viewports_state_reads_as_one_problem_with_a_loss_first() {
        // A loss is never reported as a failure, whatever else the stats say.
        assert_eq!(problem(Some("recovering: removed"), Some("no device"), Some("x"), Some("y")), Some(Problem::Recovering("recovering: removed".into())));
        let failed = |m: &str, r: &str| Some(Problem::Failed { message: m.into(), reason: r.into() });
        assert_eq!(problem(None, Some("no adapter"), Some("x"), Some("y")), failed(UNAVAILABLE, "no adapter"));
        assert_eq!(problem(None, None, Some("Present failed"), Some("y")), failed("the preview renderer failed: Present failed", "Present failed"));
        assert_eq!(problem(None, None, None, Some("oom")), failed("model could not be created on the GPU: oom", "oom"));
        assert_eq!(problem(None, None, None, None), None);
    }

    #[test]
    fn ap_prev_43_the_fallback_chip_reads_as_the_c_sharp_and_interop_loss_is_process_wide() {
        assert_eq!(FALLBACK_CHIP, "Approximate preview, without the game's shaders");
        assert_eq!(MAX_FPS, 120.0);
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert!(!note_into(&flag, "model could not be created on the GPU: oom"));
        assert!(!flag.load(std::sync::atomic::Ordering::Relaxed));
        assert!(note_into(&flag, "the compositor was lost"));
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
        // The process-wide flag gates later loads (not set here: it would reach every other test in this binary).
        assert!(!interop_unavailable());
        assert_eq!(gate(Err("BO3 install not available".into())).err().as_deref(), Some("BO3 install not available"));
    }
}
