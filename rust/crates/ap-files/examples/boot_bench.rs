//! Times the startup load against a real install, read only: `cargo run --release -p ap-files --example boot_bench
//! -- <Black Ops III folder> [runs]`. The stages are the ones `apex`'s `workbench/loading.rs` runs, in its order and
//! on the same threads' worth of work; the store's part (what the UI thread does with each drain) is timed too.

#![allow(clippy::print_stdout, clippy::disallowed_methods, clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ap_files::sources::{DeffileDir, DiskBodies, DrainTiming, WaveBatch, load_wave, split_waves};
use ap_gdt::encoding::GdtEncoding;
use ap_model::store::AssetStore;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

struct Run {
    enumerate: Duration,
    schemas: Duration,
    waves: Duration,
    store: Duration,
    total: Duration,
    gdts: usize,
    assets: usize,
}

fn schemas(root: &Path) -> usize {
    let dir = root.join("share").join("raw").join("techsetdefs_stable_toolsgfx");
    let techsets: Option<Arc<dyn ap_gdf::techset::TechsetdefLibrary>> =
        ap_render_data::techsets::TechsetdefLibrary::new(&dir).ok().map(|l| Arc::new(l) as _);
    let loaded = ap_gdf::load_all(&DeffileDir(root.join("deffiles")), techsets.clone(), &mut |_| {});
    let runtime = ap_gdf::GdfRuntime::new(techsets);
    loaded.register_all(&runtime);
    loaded.schemas.len()
}

fn run(root: &Path, timing: DrainTiming) -> Run {
    let enc = GdtEncoding::for_code_page(1252);
    let start = Instant::now();
    let sources = ap_files::enumerate_gdts_in(root);
    let enumerate = start.elapsed();
    let (first, rest) = split_waves(sources);
    let guard = ap_files::WriteGuard::from_system();
    let mut store = AssetStore::new(Arc::new(DiskBodies::default()), enc);
    let mut store_time = Duration::ZERO;
    let mut schema_time = Duration::ZERO;
    let waves_start = Instant::now();
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| {
            let t = Instant::now();
            schemas(root);
            t.elapsed()
        });
        for wave in [&first, &rest] {
            load_wave(wave, enc, &guard, timing, &mut |b: WaveBatch| {
                let t = Instant::now();
                store.add_gdts_unresolved(b.loads);
                store_time += t.elapsed();
            });
            let t = Instant::now();
            store.resolve_types();
            store_time += t.elapsed();
        }
        schema_time = reading.join().unwrap();
    });
    Run {
        enumerate,
        schemas: schema_time,
        waves: waves_start.elapsed(),
        store: store_time,
        total: start.elapsed(),
        gdts: store.gdts().count(),
        assets: store.records().count(),
    }
}

/// Runs `f` over `items` on all cores; the wall time and the results in order.
fn par<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> (Duration, Vec<R>) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let t = Instant::now();
    let mut all: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        mine.push((i, f(item)));
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    let wall = t.elapsed();
    all.sort_by_key(|(i, _)| *i);
    (wall, all.into_iter().map(|(_, r)| r).collect())
}

/// Each stage alone, one after another, so its own cost shows.
fn breakdown(root: &Path) {
    let enc = GdtEncoding::for_code_page(1252);
    let t = Instant::now();
    let sources = ap_files::enumerate_gdts_in(root);
    println!("enumerate: {:.1} ms ({} files)", ms(t.elapsed()), sources.len());
    let (wall, files) = par(&sources, |s| std::fs::read(&s.full_path).unwrap_or_default());
    let bytes: usize = files.iter().map(Vec::len).sum();
    println!("read every GDT (16 threads): {:.1} ms ({:.1} MB)", ms(wall), bytes as f64 / 1e6);
    let (wall, _) = par(&files, |b| ap_gdt::stamp::Stamp::of(b));
    println!("stamp (XXH3) every GDT: {:.1} ms", ms(wall));
    let (wall, indexed) = par(&files, |b| ap_gdt::index::index(b, enc));
    println!("index every GDT (16 threads): {:.1} ms", ms(wall));
    let t = Instant::now();
    let one: usize = files.iter().map(|b| ap_gdt::index::index(b, enc).len()).sum();
    println!("index every GDT (1 thread): {:.1} ms ({one} assets)", ms(t.elapsed()));
    let (wall, _) = par(&sources, |s| std::fs::metadata(ap_model::sidecar::path_for(&s.full_path)).is_ok());
    println!("look for every .gdtx: {:.1} ms", ms(wall));
    let loads: Vec<ap_model::store::GdtLoad> = sources
        .iter()
        .zip(indexed)
        .zip(&files)
        .map(|((s, assets), b)| ap_model::store::GdtLoad {
            name: s.relative_name.clone(),
            path: Some(s.full_path.clone()),
            stamp: Some(ap_gdt::stamp::Stamp::of(b)),
            assets,
            sidecar: None,
        })
        .collect();
    drop(files);
    let mut store = AssetStore::new(Arc::new(DiskBodies::default()), enc);
    let t = Instant::now();
    store.add_gdts_unresolved(loads);
    println!("store: add every record: {:.1} ms", ms(t.elapsed()));
    let t = Instant::now();
    store.resolve_types();
    println!("store: resolve derived types: {:.1} ms", ms(t.elapsed()));
    let t = Instant::now();
    let dir = root.join("share").join("raw").join("techsetdefs_stable_toolsgfx");
    let techsets: Option<Arc<dyn ap_gdf::techset::TechsetdefLibrary>> =
        ap_render_data::techsets::TechsetdefLibrary::new(&dir).ok().map(|l| Arc::new(l) as _);
    println!("techsetdef library: {:.1} ms", ms(t.elapsed()));
    let t = Instant::now();
    let loaded = ap_gdf::load_all(&DeffileDir(root.join("deffiles")), techsets.clone(), &mut |_| {});
    println!("deffiles (ap_gdf::load_all): {:.1} ms ({} schemas)", ms(t.elapsed()), loaded.schemas.len());
    for threads in [1, 2, 4, 8, 16] {
        let best = (0..7)
            .map(|_| {
                let t = Instant::now();
                let loaded =
                    ap_gdf::loader::load_all_on(threads, &DeffileDir(root.join("deffiles")), techsets.clone(), &mut |_| {});
                let took = t.elapsed();
                drop(loaded);
                took
            })
            .min()
            .unwrap();
        println!("  deffiles on {threads} threads: best of 7 {:.1} ms", ms(best));
    }
    let t = Instant::now();
    let runtime = ap_gdf::GdfRuntime::new(techsets);
    loaded.register_all(&runtime);
    println!("register the schemas' programs: {:.1} ms", ms(t.elapsed()));
}

/// A launch from the snapshot against a full load: the stages' times, and that both give the store the same thing.
fn snapshot(root: &Path, runs: usize) {
    use ap_files::snapshot::{self, Entry};
    let enc = GdtEncoding::for_code_page(1252);
    let guard = ap_files::WriteGuard::from_system();
    let sources = ap_files::enumerate_gdts_in(root);
    let (_, full): (_, Vec<Entry>) = par(&sources, |s| ap_files::sources::load_entry(s, enc, &guard).0);
    let t = Instant::now();
    let chunks: Vec<Vec<u8>> = full.iter().map(|e| snapshot::encode_entry(e).unwrap()).collect();
    let bytes = snapshot::assemble(root, enc, std::time::SystemTime::now() + Duration::from_secs(10), &chunks).unwrap();
    println!("encode the snapshot: {:.1} ms ({:.1} MB)", ms(t.elapsed()), bytes.len() as f64 / 1e6);
    let file = std::env::temp_dir().join("apex-boot-bench").join("index.bin");
    snapshot::write(&file, &bytes).unwrap();
    let mut totals = Vec::new();
    for i in 0..runs {
        let start = Instant::now();
        let snap = snapshot::read(&file, root, enc).expect("the snapshot reads back");
        let read = start.elapsed();
        let t = Instant::now();
        let checked = snapshot::check(snap, enc, &guard);
        let check = t.elapsed();
        if i == 0 {
            assert_eq!((checked.reread, checked.dropped), (0, 0), "nothing changed since the snapshot");
            assert_eq!(checked.entries.len(), full.len());
            for (a, b) in checked.entries.iter().zip(&full) {
                assert_eq!((&a.load.name, &a.load.path, a.load.stamp), (&b.load.name, &b.load.path, b.load.stamp));
                assert_eq!(a.load.assets, b.load.assets, "{}", a.load.name);
                assert_eq!(a.load.sidecar.as_ref().map(|x| &x.assets), b.load.sidecar.as_ref().map(|x| &x.assets));
            }
            println!("SAME: the snapshot gives the store what a full load does ({} GDTs)", full.len());
        }
        let t = Instant::now();
        let mut store = AssetStore::new(Arc::new(DiskBodies::default()), enc);
        store.add_gdts(checked.entries.into_iter().map(|e| e.load).collect());
        let build = t.elapsed();
        let total = start.elapsed();
        println!(
            "run {i}: total {:.1} ms | read+decode {:.1} | check every file {:.1} | build the store {:.1} | {} assets",
            ms(total),
            ms(read),
            ms(check),
            ms(build),
            store.records().count()
        );
        totals.push(ms(total));
    }
    totals.sort_by(f64::total_cmp);
    println!("median snapshot launch {:.1} ms over {runs} runs", totals[totals.len() / 2]);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("the Black Ops III folder"));
    if std::env::var_os("BOOT_BENCH_SNAPSHOT").is_some() {
        snapshot(&root, args.next().and_then(|n| n.parse().ok()).unwrap_or(7));
        return;
    }
    if std::env::var_os("BOOT_BENCH_BREAKDOWN").is_some() {
        breakdown(&root);
        return;
    }
    let runs: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(5);
    let mut totals = Vec::new();
    for i in 0..runs {
        let r = run(&root, DrainTiming::default());
        println!(
            "run {i}: total {:.1} ms | enumerate {:.1} | waves+schemas wall {:.1} (schemas alone {:.1}, store work {:.1}) | {} GDTs, {} assets",
            ms(r.total),
            ms(r.enumerate),
            ms(r.waves),
            ms(r.schemas),
            ms(r.store),
            r.gdts,
            r.assets
        );
        totals.push(ms(r.total));
    }
    totals.sort_by(f64::total_cmp);
    println!("median total {:.1} ms over {runs} runs (the first run has the coldest file cache)", totals[totals.len() / 2]);
}
