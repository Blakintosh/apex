//! Auto LOD previews through Dragon (C# `AutoLodPreview` and `PreviewPaneViewModel.PrepareAutoLodsAsync`, AP-PREV-20).
//!
//! Apex never decimates: when the install's Dragon offers `auto-lod` and an xmodel's auto LODs have no cache made by
//! Dragon's algorithm, Dragon is asked to make them (`dragon -xmodel-lods <name> -root <BO3> -json`) and the preview
//! loads its caches like any other (`ModelCacheLocator::find_autogen_xmesh`). Without Dragon nothing here runs and the
//! preview reads APE's own autogen caches.
//!
//! Everything here blocks: call it on a worker thread.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ap_render_data::assets::gdt::GdtLookup as _;
use ap_render_data::assets::xmesh::XMeshData;
use ap_render_data::assets::{GpuMesh, Lz4Files, XModelLodSlot, XModelLodSlots};
use ap_render_data::hashing::{AutoLodAlgo, XModelLodParameters};
use serde_json::Value;

use super::compose::{CancelFlag, Cancelled, PreviewData};
use crate::data::RenderData;

/// The overlay's words while Dragon works.
pub const GENERATING_TEXT: &str = "Generating LODs…";

/// Longest Dragon may take for one model (big models take seconds; this is a hang guard).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

const CANCELLED_TEXT: &str = "Generating the LODs was cancelled.";

/// One LOD in Dragon's `-xmodel-lods` answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragonLod {
    pub index: i32,
    pub faces: i64,
    pub autogen: bool,
    pub cache: String,
}

/// Dragon's `-xmodel-lods … -json` answer: the LODs it made, or why it could not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragonLodResult {
    pub algo: String,
    pub lods: Vec<DragonLod>,
    pub elapsed_ms: i64,
    pub error: Option<String>,
}

impl DragonLodResult {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }

    pub fn failed(error: impl Into<String>) -> DragonLodResult {
        DragonLodResult { algo: String::new(), lods: Vec::new(), elapsed_ms: 0, error: Some(error.into()) }
    }

    /// Parses Dragon's stdout: one JSON object, `{"algo","lods":[{"index","faces","autogen","cache"}],"elapsed_ms"}`, or
    /// `{"error"}` (with a non-zero exit). A line of other output before the object is tolerated.
    pub fn parse(stdout: &str, exit_code: i32, stderr: &str) -> DragonLodResult {
        let text = stdout.trim();
        let doc: Option<Value> = serde_json::from_str::<Value>(text).ok().or_else(|| {
            let last = text.split('\n').map(str::trim).rfind(|l| l.starts_with('{'))?;
            serde_json::from_str(last).ok()
        });
        let obj = doc.as_ref().and_then(Value::as_object);
        if let Some(Value::String(e)) = obj.and_then(|o| o.get("error")) {
            return DragonLodResult::failed(e.clone());
        }
        if exit_code != 0 {
            let line = first_line(stderr);
            return DragonLodResult::failed(if line.is_empty() { format!("Dragon exited with code {exit_code}.") } else { line.to_owned() });
        }
        let Some((o, lods)) = obj.and_then(|o| Some((o, o.get("lods")?.as_array()?))) else {
            return DragonLodResult::failed("Dragon's answer could not be read.");
        };
        let lods = lods
            .iter()
            .filter_map(Value::as_object)
            .map(|l| DragonLod {
                index: l.get("index").and_then(Value::as_i64).and_then(|i| i32::try_from(i).ok()).unwrap_or(-1),
                faces: l.get("faces").and_then(Value::as_i64).unwrap_or(0),
                autogen: l.get("autogen") == Some(&Value::Bool(true)),
                cache: l.get("cache").and_then(Value::as_str).unwrap_or_default().to_owned(),
            })
            .collect();
        DragonLodResult {
            algo: o.get("algo").and_then(Value::as_str).unwrap_or_default().to_owned(),
            lods,
            elapsed_ms: o.get("elapsed_ms").and_then(Value::as_i64).unwrap_or(0),
            error: None,
        }
    }
}

fn first_line(text: &str) -> &str {
    text.split('\n').map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// The install's Dragon with `auto-lod` (from `ap_files::components::dragon_auto_lod`).
#[derive(Clone, Debug)]
pub struct Dragon {
    pub exe: PathBuf,
    /// Its decimator, with its `gate_faces`.
    pub algo: AutoLodAlgo,
    /// The hang guard ([`DEFAULT_TIMEOUT`]).
    pub timeout: Duration,
}

impl Dragon {
    /// `None` for an algorithm name that can't name a cache, or for a Dragon whose caches turned out unreadable to the
    /// preview this session ([`is_unreadable`]): the preview stays on APE's caches without asking again. Build it per
    /// load (C# `AutoLodPreview.Find`).
    pub fn new(exe: impl Into<PathBuf>, algo: &str, gate_faces: u32) -> Option<Dragon> {
        let exe = exe.into();
        if is_unreadable(&exe) {
            return None;
        }
        let mut algo = AutoLodAlgo::new(algo)?;
        algo.gate_faces = gate_faces;
        Some(Dragon { exe, algo, timeout: DEFAULT_TIMEOUT })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unreadable() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Mutex::default)
}

fn exe_key(exe: &Path) -> String {
    exe.to_string_lossy().to_lowercase()
}

/// True for a Dragon whose caches were in a format the preview can't read (the linker's `xmesh\v6`) this session.
pub fn is_unreadable(exe: &Path) -> bool {
    lock(unreadable()).contains(&exe_key(exe))
}

/// Forgets remembered runs and unreadable Dragons.
pub fn reset() {
    lock(runs()).clear();
    lock(unreadable()).clear();
}

/// What one model needs from Dragon: its auto LOD slots and their inputs, keyed for the session memo.
#[derive(Clone, Debug)]
pub struct Request {
    pub xmodel: String,
    pub key: String,
    /// The auto LODs with no cache made by the algorithm, with their source `.xmodel_bin`.
    pub missing: Vec<(XModelLodSlot, PathBuf)>,
    pub parameters: XModelLodParameters,
}

fn percent(slot: &XModelLodSlot) -> u32 {
    slot.percent.max(0) as u32
}

/// The auto LODs of `xmodel`, with those that have no cache made by `algo` in [`Request::missing`]; `None` when the
/// model has no auto LODs Dragon makes (or can't be read, or a source file is missing: the preview reports that itself).
/// Hashes source files.
pub fn missing(data: &RenderData, xmodel: &str, algo: &AutoLodAlgo) -> Option<Request> {
    let entry = data.gdt.find_typed(xmodel, "xmodel")?;
    let fields: Vec<(&String, &String)> = entry.fields.iter().collect();
    let parameters = XModelLodParameters::from_gdt(&fields);
    let mut missing = Vec::new();
    let mut key = format!("{xmodel}|{}", algo.name());
    let mut any = false;
    let mut source_faces = 0usize;
    for slot in XModelLodSlots::read(&entry.fields) {
        if !slot.autogen {
            source_faces = if algo.gate_faces > 0 { authored_faces(data, &slot.file, &parameters) } else { 0 };
            continue;
        }
        if source_faces < algo.gate_faces as usize {
            continue; // below the gate Dragon decimates as the stock tools do: APE's caches are its LODs
        }
        any = true;
        let bin = data.models.resolve_model_export_path(&slot.file);
        // the source file is missing: Dragon can't help, the preview says what's wrong
        let name = data.models.auto_lod_file_name(&bin, &parameters, percent(&slot), algo)?;
        key.push('|');
        key.push_str(&name.file);
        if data.models.find_autogen_xmesh(&bin, &parameters, percent(&slot), Some(algo)).is_none() {
            missing.push((slot, bin));
        }
    }
    any.then(|| Request { xmodel: xmodel.to_owned(), key, missing, parameters })
}

/// Faces of an authored LOD (its cache, as the preview loads it); 0 when it has none.
fn authored_faces(data: &RenderData, file: &str, parameters: &XModelLodParameters) -> usize {
    let Some(loc) = data.models.find_xmesh(&data.models.resolve_model_export_path(file), parameters, 100, None) else { return 0 };
    let mesh = match &loc.payload {
        Some(p) => XMeshData::parse(p, &loc.path.to_string_lossy()),
        None => XMeshData::load(&loc.path, &Lz4Files),
    };
    mesh.ok().and_then(|m| GpuMesh::from_xmesh(&m).ok()).map_or(0, |g| g.surfaces.iter().map(|s| s.triangle_count).sum())
}

/// True when `path` is an xmesh the preview can read (ToolsGfx `xmeshes\v39`).
pub fn is_preview_xmesh(path: &Path) -> bool {
    XMeshData::load(path, &Lz4Files).is_ok()
}

// One run per model and inputs at a time; a failure is remembered for the session, so editing other fields or reopening
// the asset doesn't run Dragon again until the inputs change.
struct Run {
    state: Mutex<RunState>,
    done: Condvar,
    kill: CancelFlag,
}

#[derive(Default)]
struct RunState {
    result: Option<DragonLodResult>,
    waiters: usize,
}

fn runs() -> &'static Mutex<HashMap<String, Arc<Run>>> {
    static RUNS: OnceLock<Mutex<HashMap<String, Arc<Run>>>> = OnceLock::new();
    RUNS.get_or_init(Mutex::default)
}

fn forget_run(key: &str, run: &Arc<Run>) {
    let mut map = lock(runs());
    if map.get(key).is_some_and(|r| Arc::ptr_eq(r, run)) {
        map.remove(key);
    }
}

/// Asks Dragon for the model's LODs (once per [`Request::key`]; concurrent callers share the run), then records where
/// it wrote the auto LODs. Cancelling stops this caller waiting; the run itself is killed when no caller waits for it
/// any more. `Err` only for this caller's cancel.
pub fn generate(data: &Arc<RenderData>, dragon: &Dragon, install_root: &Path, request: &Request, cancel: &CancelFlag) -> Result<DragonLodResult, Cancelled> {
    let key = request.key.to_lowercase();
    let run = {
        let mut map = lock(runs());
        let run = map
            .entry(key.clone())
            .or_insert_with(|| start(data.clone(), dragon.clone(), install_root.to_path_buf(), request.clone()))
            .clone();
        lock(&run.state).waiters += 1;
        run
    };
    let mut state = lock(&run.state);
    loop {
        if let Some(result) = state.result.clone() {
            state.waiters -= 1;
            drop(state);
            if result.ok() {
                forget_run(&key, &run); // the caches answer from now on
            }
            return Ok(result);
        }
        if cancel.load(Ordering::Relaxed) {
            state.waiters -= 1;
            drop(state);
            // a cancelled run is not a result to remember; nobody else waiting: stop it
            let mut map = lock(runs());
            let st = lock(&run.state);
            if st.waiters == 0 && st.result.is_none() {
                run.kill.store(true, Ordering::Relaxed);
                if map.get(&key).is_some_and(|r| Arc::ptr_eq(r, &run)) {
                    map.remove(&key);
                }
            }
            return Err(Cancelled);
        }
        state = run.done.wait_timeout(state, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
    }
}

fn start(data: Arc<RenderData>, dragon: Dragon, install: PathBuf, request: Request) -> Arc<Run> {
    let run = Arc::new(Run { state: Mutex::default(), done: Condvar::new(), kill: Arc::new(AtomicBool::new(false)) });
    let worker = run.clone();
    let spawned = thread::Builder::new().name("dragon auto lods".into()).spawn(move || {
        let result = run_checked(&data, &dragon, &install, &request, &worker.kill);
        lock(&worker.state).result = Some(result);
        worker.done.notify_all();
    });
    if let Err(e) = spawned {
        lock(&run.state).result = Some(DragonLodResult::failed(format!("Dragon could not start: {e}")));
    }
    run
}

fn run_checked(data: &RenderData, dragon: &Dragon, install: &Path, request: &Request, kill: &AtomicBool) -> DragonLodResult {
    let result = run_dragon(&dragon.exe, &request.xmodel, install, kill, dragon.timeout);
    if !result.ok() {
        return result;
    }
    if !result.algo.is_empty() && result.algo != dragon.algo.name() {
        return DragonLodResult::failed(format!("Dragon made {} LODs, but its registry entry says {}.", result.algo, dragon.algo.name()));
    }
    let with_error = |e: String| DragonLodResult { error: Some(e), ..result.clone() };
    for (slot, bin) in &request.missing {
        let lod = result.lods.iter().find(|l| usize::try_from(l.index).ok() == Some(slot.index) && l.autogen);
        let Some(lod) = lod.filter(|l| !l.cache.is_empty() && Path::new(&l.cache).is_file()) else {
            return with_error(format!("Dragon did not write LOD {}.", slot.index));
        };
        // Dragon writes the linker's cache (xmesh\v6); the preview reads ToolsGfx xmeshes (v39)
        if !is_preview_xmesh(Path::new(&lod.cache)) {
            lock(unreadable()).insert(exe_key(&dragon.exe)); // don't run it again this session: each run is seconds of work
            return with_error(format!("Dragon's LOD {} is in the linker's cache format, which the preview can't read yet.", slot.index));
        }
        data.models.remember_auto_lod(bin, &request.parameters, percent(slot), &dragon.algo, Path::new(&lod.cache));
    }
    result
}

/// Kills a started child with everything it started.
struct Killer {
    #[cfg(windows)]
    job: winx::jobs::JobObject,
    #[cfg(not(windows))]
    pid: u32,
}

impl Killer {
    fn spawn(command: &mut Command) -> Result<(Child, Killer), String> {
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            static PRIVATE: std::sync::Once = std::sync::Once::new();
            // The child must get only the pipes made for it, not this process's own console handles.
            PRIVATE.call_once(winx::processes::keep_std_handles_private);
            let job = winx::jobs::JobObject::new(winx::jobs::OnClose::Kill).map_err(|e| e.to_string())?;
            let child = job.spawn(command, CREATE_NO_WINDOW).map_err(|e| e.to_string())?;
            Ok((child, Killer { job }))
        }
        #[cfg(not(windows))]
        {
            let child = command.spawn().map_err(|e| e.to_string())?;
            let pid = child.id();
            Ok((child, Killer { pid }))
        }
    }

    fn kill_tree(&self) {
        #[cfg(windows)]
        {
            let _ = self.job.terminate(1);
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("kill").arg("-9").arg(self.pid.to_string()).status();
        }
    }
}

fn read_all(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Runs `exe -xmodel-lods name -root install -json` in the exe's folder, with no window, and reads its answer; killed
/// (with its children) when `kill` is set or after `timeout`.
pub fn run_dragon(exe: &Path, xmodel: &str, install: &Path, kill: &AtomicBool, timeout: Duration) -> DragonLodResult {
    let mut command = Command::new(exe);
    command.arg("-xmodel-lods").arg(xmodel).arg("-root").arg(install).arg("-json");
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) {
        command.current_dir(dir);
    }
    let (mut child, killer) = match Killer::spawn(&mut command) {
        Ok(p) => p,
        Err(e) => return DragonLodResult::failed(format!("Dragon could not start: {e}")),
    };
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    let (exited, exit) = mpsc::channel();
    thread::spawn(move || {
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        let _ = exited.send(code);
    });
    let deadline = Instant::now() + timeout;
    let code = loop {
        match exit.recv_timeout(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(50))) {
            Ok(code) => break code,
            Err(RecvTimeoutError::Disconnected) => break -1,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let stop = if kill.load(Ordering::Relaxed) {
            Some(CANCELLED_TEXT.to_owned())
        } else if Instant::now() >= deadline {
            Some(format!("Dragon took longer than {:.0} s.", timeout.as_secs_f64()))
        } else {
            None
        };
        if let Some(error) = stop {
            killer.kill_tree();
            let _ = exit.recv();
            return DragonLodResult::failed(error);
        }
    };
    // Anything it left running would hold the pipes open.
    killer.kill_tree();
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    DragonLodResult::parse(&out, code, &err)
}

/// The decimator the preview's auto LODs come from and a note for the stats line, after asking Dragon for the ones it
/// has not made yet (`generating` is called just before it runs: the pane shows [`GENERATING_TEXT`]). Without Dragon:
/// `(None, None)`, and the preview reads APE's autogen caches; for a model with no auto LODs Dragon makes: the algorithm
/// and no note. When Dragon fails, `(None, "Dragon couldn't make the auto LODs: …")`. A success forgets the prepared
/// model, so it is built again from the new caches.
pub fn prepare_auto_lods(
    pd: &PreviewData,
    name: &str,
    dragon: Option<&Dragon>,
    generating: &dyn Fn(),
    cancel: &CancelFlag,
) -> Result<(Option<AutoLodAlgo>, Option<String>), Cancelled> {
    let Some(dragon) = dragon else { return Ok((None, None)) };
    let Some(request) = missing(&pd.data, name, &dragon.algo) else { return Ok((Some(dragon.algo.clone()), None)) };
    let note = format!("auto LODs by Dragon ({})", dragon.algo.name());
    if request.missing.is_empty() {
        return Ok((Some(dragon.algo.clone()), Some(note)));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled);
    }
    generating();
    let result = generate(&pd.data, dragon, &pd.data.install.root, &request, cancel)?;
    if let Some(e) = result.error {
        return Ok((None, Some(format!("Dragon couldn't make the auto LODs: {e}"))));
    }
    pd.cache.forget(&format!("xmodel|{name}"));
    Ok((Some(dragon.algo.clone()), Some(note)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataOptions;
    use ap_render_data::conversion::CachePolicy;

    #[allow(clippy::disallowed_methods)] // the tests stand in for a user who waits
    fn pause(d: Duration) {
        thread::sleep(d);
    }

    fn algo(name: &str) -> AutoLodAlgo {
        AutoLodAlgo::new(name).unwrap()
    }

    #[test]
    fn ap_prev_20_parse_good() {
        let out = r#"{"algo":"hybrid-1","lods":[{"index":0,"faces":1200,"autogen":false,"cache":""},{"index":1,"faces":600,"autogen":true,"cache":"C:\\c\\pct50.lz4"},5],"elapsed_ms":42}"#;
        let r = DragonLodResult::parse(out, 0, "");
        assert!(r.ok());
        assert_eq!(r.algo, "hybrid-1");
        assert_eq!(r.elapsed_ms, 42);
        assert_eq!(r.lods.len(), 2);
        assert_eq!(r.lods[1], DragonLod { index: 1, faces: 600, autogen: true, cache: r"C:\c\pct50.lz4".into() });
    }

    #[test]
    fn ap_prev_20_parse_error_object_wins_over_exit_code() {
        let r = DragonLodResult::parse("{\"error\":\"xmodel 'x' not found\"}\n", 3, "something on stderr");
        assert_eq!(r.error.as_deref(), Some("xmodel 'x' not found"));
    }

    #[test]
    fn ap_prev_20_parse_tolerates_a_line_before_the_object() {
        let r = DragonLodResult::parse("Dragon 1.4.0\r\n{\"algo\":\"hybrid-1\",\"lods\":[]}\r\n", 0, "");
        assert!(r.ok());
        assert_eq!(r.algo, "hybrid-1");
        assert!(r.lods.is_empty());
        let bad_values = DragonLodResult::parse(r#"{"lods":[{"index":1.5,"faces":"x","autogen":1}]}"#, 0, "");
        assert_eq!(bad_values.lods, vec![DragonLod { index: -1, faces: 0, autogen: false, cache: String::new() }]);
    }

    #[test]
    fn ap_prev_20_parse_non_zero_exit() {
        assert_eq!(DragonLodResult::parse("", 2, "\n  boom: no install\nmore\n").error.as_deref(), Some("boom: no install"));
        assert_eq!(DragonLodResult::parse("{\"lods\":[]}", -5, "  ").error.as_deref(), Some("Dragon exited with code -5."));
    }

    #[test]
    fn ap_prev_20_parse_garbage() {
        for out in ["", "not json", "[1,2]", "{\"algo\":\"x\"}", "{\"lods\":{}}"] {
            assert_eq!(DragonLodResult::parse(out, 0, "").error.as_deref(), Some("Dragon's answer could not be read."), "{out}");
        }
    }

    #[test]
    fn ap_prev_20_dragon_refuses_bad_names() {
        assert!(Dragon::new("C:/d/dragon.exe", "bad name", 0).is_none());
        let d = Dragon::new("C:/d/dragon.exe", "hybrid-1", 5000).unwrap();
        assert_eq!(d.algo.gate_faces, 5000);
        assert_eq!(d.timeout, DEFAULT_TIMEOUT);
    }

    /// A fake install: one xmodel `m` with an authored LOD0 and `autos` auto LODs.
    struct Fake {
        dir: tempfile::TempDir,
        data: Arc<RenderData>,
    }

    fn fake(autos: usize, write_bin: bool) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("bo3");
        std::fs::create_dir_all(root.join("source_data")).unwrap();
        std::fs::create_dir_all(root.join("model_export")).unwrap();
        if write_bin {
            std::fs::write(root.join("model_export").join("m.xmodel_bin"), b"not really a model").unwrap();
        }
        let keys = ["autogenMediumLod", "autogenLowLod", "autogenLowestLod"];
        let mut fields = "\t\t\"filename\" \"m.xmodel_bin\"\n".to_owned();
        for k in keys.iter().take(autos) {
            fields.push_str(&format!("\t\t\"{k}\" \"1\"\n"));
        }
        let gdt = format!("{{\n\t\"m\" ( \"xmodel.gdf\" )\n\t{{\n{fields}\t}}\n}}\n");
        std::fs::write(root.join("source_data").join("t.gdt"), gdt).unwrap();
        let policy = CachePolicy { use_ape_cache: true, use_apex_cache: true, convert_missing: false };
        let data = RenderData::open(&root, DataOptions { apex_cache_root: Some(dir.path().join("cache")), policy, ..DataOptions::default() }).unwrap();
        Fake { dir, data: Arc::new(data) }
    }

    #[test]
    fn ap_prev_20_missing_lists_auto_lods_without_a_cache() {
        let f = fake(2, true);
        let a = algo("hybrid-1");
        let r = missing(&f.data, "m", &a).unwrap();
        assert_eq!(r.xmodel, "m");
        assert_eq!(r.missing.iter().map(|(s, _)| s.index).collect::<Vec<_>>(), vec![1, 2]);
        assert!(r.missing[0].1.ends_with("m.xmodel_bin"));
        let parts: Vec<&str> = r.key.split('|').collect();
        assert_eq!(&parts[..2], &["m", "hybrid-1"]);
        assert_eq!(parts.len(), 4);
        assert!(parts[2].starts_with("pct50_lodh1_") && parts[3].starts_with("pct25_lodh1_"), "{}", r.key);

        // A cache made by the algorithm answers for its slot.
        let dir = f.data.models.dirs().apex_xmesh.join("m");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(parts[2]), vec![1u8; 64]).unwrap();
        let r = missing(&f.data, "m", &a).unwrap();
        assert_eq!(r.missing.iter().map(|(s, _)| s.index).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn ap_prev_20_missing_none_without_auto_lods_or_source() {
        assert!(missing(&fake(0, true).data, "m", &algo("hybrid-1")).is_none());
        assert!(missing(&fake(1, false).data, "m", &algo("hybrid-1")).is_none());
        assert!(missing(&fake(1, true).data, "nope", &algo("hybrid-1")).is_none());
        // Below the gate (no authored cache: 0 faces) Dragon makes nothing.
        let mut gated = algo("hybrid-1");
        gated.gate_faces = 10;
        assert!(missing(&fake(1, true).data, "m", &gated).is_none());
    }

    /// A Dragon that is a `.cmd` script: counts its runs in `runs.txt` next to it, then runs `body`.
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(format!("{name}.cmd"));
        std::fs::write(&path, format!("@echo off\r\necho x>>\"%~dp0{name}.runs\"\r\n{body}\r\n")).unwrap();
        path
    }

    fn run_count(exe: &Path) -> usize {
        std::fs::read_to_string(exe.with_extension("runs")).map_or(0, |s| s.lines().count())
    }

    fn json_echo(algo: &str, lods: &[(i32, &Path)]) -> String {
        let lods: Vec<String> = lods
            .iter()
            .map(|(i, p)| format!("{{\"index\":{i},\"faces\":10,\"autogen\":true,\"cache\":{}}}", serde_json::to_string(&p.to_string_lossy()).unwrap()))
            .collect();
        format!("echo {{\"algo\":\"{algo}\",\"lods\":[{}],\"elapsed_ms\":1}}", lods.join(","))
    }

    fn dragon(exe: &Path) -> Dragon {
        Dragon { exe: exe.to_path_buf(), algo: algo("hybrid-1"), timeout: DEFAULT_TIMEOUT }
    }

    fn request(f: &Fake, key: &str) -> Request {
        let mut r = missing(&f.data, "m", &algo("hybrid-1")).unwrap();
        r.key = format!("{key}|{}", f.dir.path().display());
        r
    }

    fn flag() -> CancelFlag {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn ap_prev_20_generate_runs_dragon_with_its_arguments() {
        let f = fake(1, true);
        let root = f.data.install.root.clone();
        let exe = script(f.dir.path(), "args", "echo Dragon says hi\r\necho %~1^|%~2^|%~3^|%~4^|%~5^|%CD%>\"%~dp0args.txt\"\r\necho {\"lods\":[]}");
        let mut req = request(&f, "args");
        req.missing.clear();
        let r = generate(&f.data, &dragon(&exe), &root, &req, &flag()).unwrap();
        assert!(r.ok(), "{r:?}");
        let args = std::fs::read_to_string(f.dir.path().join("args.txt")).unwrap();
        assert_eq!(args.trim(), format!("-xmodel-lods|m|-root|{}|-json|{}", root.display(), f.dir.path().display()));
        // A success is not remembered: the caches answer next time, and a second ask runs again.
        generate(&f.data, &dragon(&exe), &root, &req, &flag()).unwrap();
        assert_eq!(run_count(&exe), 2);
    }

    #[test]
    fn ap_prev_20_generate_failures_are_remembered_per_key() {
        let f = fake(1, true);
        let root = f.data.install.root.clone();
        let exe = script(f.dir.path(), "fail", "echo it broke 1>&2\r\nexit /b 3");
        let req = request(&f, "fail");
        for _ in 0..2 {
            let r = generate(&f.data, &dragon(&exe), &root, &req, &flag()).unwrap();
            assert_eq!(r.error.as_deref(), Some("it broke"));
        }
        assert_eq!(run_count(&exe), 1);
        let mut other = req.clone();
        other.key.push_str("|changed");
        generate(&f.data, &dragon(&exe), &root, &other, &flag()).unwrap();
        assert_eq!(run_count(&exe), 2);
    }

    #[test]
    fn ap_prev_20_generate_shares_one_run_between_callers() {
        let f = fake(1, true);
        let root = f.data.install.root.clone();
        let exe = script(f.dir.path(), "shared", "ping -n 2 127.0.0.1 >nul\r\necho {\"algo\":\"other-2\",\"lods\":[]}");
        let req = request(&f, "shared");
        let results: Vec<DragonLodResult> = thread::scope(|s| {
            let ask = || generate(&f.data, &dragon(&exe), &root, &req, &flag()).unwrap();
            [s.spawn(ask), s.spawn(ask), s.spawn(ask)].map(|h| h.join().unwrap()).to_vec()
        });
        assert_eq!(run_count(&exe), 1);
        for r in results {
            assert_eq!(r.error.as_deref(), Some("Dragon made other-2 LODs, but its registry entry says hybrid-1."));
        }
    }

    #[test]
    fn ap_prev_20_generate_needs_every_missing_lod() {
        let f = fake(2, true);
        let root = f.data.install.root.clone();
        let cache = f.dir.path().join("lod1.lz4");
        std::fs::write(&cache, vec![0u8; 64]).unwrap();
        let exe = script(f.dir.path(), "partial", &json_echo("hybrid-1", &[(1, &cache)]));
        let r = generate(&f.data, &dragon(&exe), &root, &request(&f, "partial"), &flag()).unwrap();
        // LOD 1's file is no xmesh the preview reads: that is the first problem.
        assert_eq!(r.error.as_deref(), Some("Dragon's LOD 1 is in the linker's cache format, which the preview can't read yet."));
        assert!(is_unreadable(&exe));
        assert!(Dragon::new(&exe, "hybrid-1", 0).is_none());

        let exe = script(f.dir.path(), "nolod", &json_echo("hybrid-1", &[(2, &cache)]));
        let r = generate(&f.data, &dragon(&exe), &root, &request(&f, "nolod"), &flag()).unwrap();
        assert_eq!(r.error.as_deref(), Some("Dragon did not write LOD 1."));
        assert!(!is_unreadable(&exe));
    }

    #[test]
    fn ap_prev_20_generate_start_failure_and_timeout() {
        let f = fake(1, true);
        let root = f.data.install.root.clone();
        let r = generate(&f.data, &dragon(&f.dir.path().join("missing.exe")), &root, &request(&f, "nostart"), &flag()).unwrap();
        assert!(r.error.as_deref().unwrap().starts_with("Dragon could not start: "), "{r:?}");

        let exe = script(f.dir.path(), "hang", "ping -n 30 127.0.0.1 >nul\r\necho {\"lods\":[]}");
        let mut d = dragon(&exe);
        d.timeout = Duration::from_secs(1);
        let began = Instant::now();
        let r = generate(&f.data, &d, &root, &request(&f, "hang"), &flag()).unwrap();
        assert_eq!(r.error.as_deref(), Some("Dragon took longer than 1 s."));
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    /// Cancels `generate` once the script has counted `runs` runs; true when it came back cancelled, quickly.
    fn cancel_after(f: &Fake, exe: &Path, req: &Request, runs: usize) -> bool {
        let cancel = flag();
        let c = cancel.clone();
        let counted = exe.to_path_buf();
        let t = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while run_count(&counted) < runs && Instant::now() < deadline {
                pause(Duration::from_millis(20));
            }
            c.store(true, Ordering::Relaxed);
            Instant::now()
        });
        let cancelled = generate(&f.data, &dragon(exe), &f.data.install.root, req, &cancel).is_err();
        let at = t.join().unwrap();
        cancelled && at.elapsed() < Duration::from_secs(5)
    }

    #[test]
    fn ap_prev_20_cancel_alone_stops_the_run_and_is_not_remembered() {
        let f = fake(1, true);
        let exe = script(f.dir.path(), "cancel", "ping -n 30 127.0.0.1 >nul
echo {\"lods\":[]}");
        let req = request(&f, "cancel");
        assert!(cancel_after(&f, &exe, &req, 1));
        // The next ask starts a new run.
        assert!(cancel_after(&f, &exe, &req, 2));
        assert_eq!(run_count(&exe), 2);
    }

    /// The C# killed a shared run as soon as the preview that started it was closed, so another preview still waiting
    /// on the same model got "Generating the LODs was cancelled." and fell back to APE's LODs. The run now lives while
    /// anyone waits for it.
    #[test]
    fn ap_prev_fix_20_shared_run_survives_its_starter_cancelling() {
        let f = fake(1, true);
        let root = f.data.install.root.clone();
        let exe = script(f.dir.path(), "survive", "ping -n 5 127.0.0.1 >nul\r\necho {\"algo\":\"hybrid-1\",\"lods\":[]}");
        let req = request(&f, "survive");
        let starter = flag();
        thread::scope(|s| {
            let a = s.spawn(|| generate(&f.data, &dragon(&exe), &root, &req, &starter));
            let deadline = Instant::now() + Duration::from_secs(10);
            while run_count(&exe) < 1 && Instant::now() < deadline {
                pause(Duration::from_millis(20));
            }
            let b = s.spawn(|| generate(&f.data, &dragon(&exe), &root, &req, &flag()));
            pause(Duration::from_millis(400));
            starter.store(true, Ordering::Relaxed);
            assert!(a.join().unwrap().is_err());
            let r = b.join().unwrap().unwrap();
            assert_eq!(r.error.as_deref(), Some("Dragon did not write LOD 1."));
        });
        assert_eq!(run_count(&exe), 1);
    }
}
