//! The GDT watcher for the app (C# `MainViewModel` `OnDiskBatch`, `ApplyDiskBatch`; AP-DATA-29..31, AP-SAVE-25):
//! every GDT root of the install is watched; each settled burst is re-read on the watcher's thread, Apex's own saves
//! are dropped by hash, and the rest go through the store's reload rules. While a save runs, batches wait for it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ap_files::sources::{Reindexed, reindex, reindex_many};
use ap_files::watcher::GdtWatcher;
use ap_gdt::encoding::GdtEncoding;
use ap_model::record::GdtId;
use ap_model::store::{AssetStore, DiskChange};
use futures::StreamExt as _;
use titanium::prelude::*;

use super::Persist;
use super::save::path_key;
use crate::guard::GuardedSpawn as _;

/// One burst, re-read.
#[derive(Default, Debug)]
pub struct Reread {
    pub changed: Vec<Reindexed>,
    pub deleted: Vec<PathBuf>,
    /// Couldn't be read yet (another program is still writing): asked for again.
    pub unreadable: Vec<PathBuf>,
}

#[derive(Default)]
pub struct WatchState {
    watcher: Option<GdtWatcher>,
    task: Option<Task<()>>,
    reload: Option<Task<()>>,
    /// Batches that came while a save ran.
    pending: Vec<Reread>,
    /// The read of GDTs the launch's snapshot didn't have ([`Persist::found_on_disk`]).
    late: Option<Task<()>>,
}

fn reread_into(out: &mut Reread, path: &Path, enc: GdtEncoding) {
    sort_into(out, path, reindex(path, enc));
}

fn sort_into(out: &mut Reread, path: &Path, read: std::io::Result<Reindexed>) {
    match read {
        Ok(r) => out.changed.push(r),
        Err(e) if e.kind() == ErrorKind::NotFound => out.deleted.push(path.to_path_buf()),
        Err(_) => out.unreadable.push(path.to_path_buf()),
    }
}

/// One burst's files, read together on all cores (AP-DATA-31) rather than one by one on the watcher's thread, in the
/// order the burst named them; each GDT's `.gdtx` comes with it ([`with_sidecars`]).
pub fn reread(paths: &[PathBuf], enc: GdtEncoding) -> Reread {
    let mut out = Reread::default();
    for (path, read) in paths.iter().zip(reindex_many(paths, enc)) {
        sort_into(&mut out, path, read);
    }
    with_sidecars(&mut out, enc);
    out
}

/// Every GDT read in `out` is read with its `.gdtx` when it has one and the burst didn't bring it: a GDT that
/// arrives after its `.gdtx` (the extension file was dropped in first, with no GDT to belong to) finds it then
/// (AP-SAVE-26). The store skips a sidecar it already holds at that stamp.
fn with_sidecars(out: &mut Reread, enc: GdtEncoding) {
    let wanted: Vec<PathBuf> = out
        .changed
        .iter()
        .map(|r| r.path.clone())
        .filter(|p| !is_sidecar(p))
        .map(|p| ap_model::sidecar::path_for(&p))
        .filter(|x| !out.changed.iter().any(|r| same_path(&r.path, x)))
        .collect();
    for (x, read) in wanted.iter().zip(reindex_many(&wanted, enc)) {
        match read {
            Ok(r) => out.changed.push(r),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => out.unreadable.push(x.clone()),
        }
    }
}

pub(super) fn is_sidecar(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdtx"))
}

/// `path` relative to `root` with forward slashes, as the catalog names GDTs; the full path outside it.
fn relative(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// The name the store knows a file by: its GDT's name (a `.gdtx`: its GDT's name plus `x`), else as the catalog
/// would name it.
pub fn name_for(store: &AssetStore, root: &Path, path: &Path) -> String {
    let (gdt_path, suffix) = if is_sidecar(path) {
        let text = path.to_string_lossy();
        (PathBuf::from(&text[..text.len() - 1]), "x")
    } else {
        (path.to_path_buf(), "")
    };
    let known = store.gdts().find(|(_, g)| g.path().is_some_and(|p| same_path(p, &gdt_path)));
    let name = known.map_or_else(|| relative(root, &gdt_path), |(_, g)| g.name().to_owned());
    format!("{name}{suffix}")
}

/// What the store takes from a burst: Apex's own writes left out (same hash as it wrote), names as the store has
/// them. Returns the changes and the deleted names.
pub fn to_disk_batch(
    store: &AssetStore,
    root: &Path,
    batch: &Reread,
    own_writes: &std::collections::HashMap<String, u128>,
) -> (Vec<DiskChange>, Vec<String>) {
    let changes = batch
        .changed
        .iter()
        .filter(|r| own_writes.get(&path_key(&r.path)) != Some(&r.stamp.content.hash))
        .map(|r| DiskChange {
            name: name_for(store, root, &r.path),
            path: r.path.clone(),
            stamp: Some(r.stamp.content),
            assets: r.assets.clone(),
        })
        .collect();
    let deleted = batch.deleted.iter().map(|p| name_for(store, root, p)).collect();
    (changes, deleted)
}

impl Persist {
    /// Watches the install's GDT roots (started off the UI thread: the first snapshot of a root reads it).
    pub(super) fn start_watcher(&mut self, root: PathBuf, enc: GdtEncoding, cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Reread>();
        let started = cx.guarded_spawn(move || {
            let watcher = GdtWatcher::new(move |batch| {
                let paths: Vec<PathBuf> = batch.changed.iter().map(|c| c.path.clone()).collect();
                let mut out = reread(&paths, enc);
                out.deleted.extend(batch.deleted);
                tx.unbounded_send(out).ok();
            });
            watcher.watch_all(&ap_files::gdt_roots_in(&root));
            watcher
        });
        self.watch.task = Some(cx.spawn(async move |this, cx| {
            let watcher = started.await;
            if this.update(cx, |p, _| p.watch.watcher = watcher).is_err() {
                return;
            }
            while let Some(batch) = rx.next().await {
                if this.update(cx, |p, cx| p.guard(cx, |p, cx| p.on_disk_batch(batch, cx))).is_err() {
                    return;
                }
            }
        }));
    }

    /// GDTs the install has that the launch's snapshot of it didn't (added since the launch before): read off the UI
    /// thread and taken in as the watcher's batches are.
    pub(crate) fn found_on_disk(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(document) = &self.document else { return };
        let enc = document.read(cx).store.encoding();
        let read = cx.guarded_spawn(move || reread(&paths, enc));
        self.watch.late = Some(cx.spawn(async move |this, cx| {
            if let Some(batch) = read.await {
                this.update(cx, |p, cx| p.guard(cx, |p, cx| p.on_disk_batch(batch, cx))).ok();
            }
        }));
    }

    fn on_disk_batch(&mut self, batch: Reread, cx: &mut Context<Self>) {
        if self.save.busy {
            self.watch.pending.push(batch);
            return;
        }
        self.apply_disk(batch, true, cx);
    }

    /// Batches held back by a save, now it's done.
    pub(super) fn after_save(&mut self, cx: &mut Context<Self>) {
        for batch in std::mem::take(&mut self.watch.pending) {
            self.apply_disk(batch, true, cx);
        }
    }

    fn apply_disk(&mut self, batch: Reread, skip_own: bool, cx: &mut Context<Self>) {
        if let Some(w) = &self.watch.watcher {
            for p in &batch.unreadable {
                w.retry(p);
            }
        }
        let Some(document) = self.document.clone() else { return };
        let Some(root) = document.read(cx).root.clone() else { return };
        for r in &batch.changed {
            self.save.last_write.insert(r.path.clone(), r.stamp.last_write);
        }
        let none = std::collections::HashMap::new();
        let own = if skip_own { &self.save.own_writes } else { &none };
        let (changes, deleted) = to_disk_batch(&document.read(cx).store, &root, &batch, own);
        if changes.is_empty() && deleted.is_empty() {
            return;
        }
        let gdt_changed = changes.iter().any(|c| !is_sidecar(&c.path)) || batch.deleted.iter().any(|p| !is_sidecar(p));
        if let Some(bodies) = document.read(cx).bodies.clone() {
            for c in &changes {
                bodies.invalidate(&c.path);
            }
            for p in &batch.deleted {
                bodies.invalidate(p);
            }
        }
        let status = document.update(cx, |d, cx| {
            let report = d.store.apply_disk_batch(changes, &deleted);
            cx.notify();
            report.status(|g| d.store.gdt(g).assets().len())
        });
        if gdt_changed {
            cx.emit(super::PersistEvent::DiskGdtsChanged { reload: true });
        }
        self.drain_store_events(cx);
        if let Some(line) = status {
            self.note(line, cx);
        }
    }

    /// Re-reads GDTs (and their `.gdtx`) as the watcher would, off the UI thread.
    pub(super) fn reload_task(&self, gdts: Vec<GdtId>, cx: &mut Context<Self>) -> Task<Option<Reread>> {
        let Some(document) = &self.document else { return Task::ready(None) };
        let store = &document.read(cx).store;
        let enc = store.encoding();
        let mut paths: Vec<(PathBuf, bool)> = Vec::new();
        for g in gdts {
            let gdt = store.gdt(g);
            if let Some(p) = gdt.path() {
                paths.push((p.to_path_buf(), false));
                let had_sidecar = gdt.sidecar().is_some_and(|x| x.path().is_some());
                paths.push((ap_model::sidecar::path_for(p), had_sidecar));
            }
        }
        cx.guarded_spawn(move || {
            let mut out = Reread::default();
            for (path, report_missing) in paths {
                let mut one = Reread::default();
                reread_into(&mut one, &path, enc);
                out.changed.extend(one.changed);
                out.unreadable.extend(one.unreadable);
                // A GDT gone, or a .gdtx the session had that is gone, is a deletion; a .gdtx that never was is not.
                if is_sidecar(&path) && !report_missing {
                    continue;
                }
                out.deleted.extend(one.deleted);
            }
            out
        })
    }

    /// Applies a re-read made by [`Persist::reload_task`] (a resolved conflict, a restored backup): not filtered as
    /// Apex's own write.
    pub(super) fn apply_reindexed(&mut self, reread: Option<Reread>, cx: &mut Context<Self>) {
        if let Some(r) = reread {
            self.apply_disk(r, false, cx);
        }
    }

    /// Keeps a reload's task until the next one replaces it.
    pub(super) fn watch_reload(&mut self, task: Task<()>) {
        self.watch.reload = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_31_relative_names_use_forward_slashes() {
        assert_eq!(relative(Path::new(r"C:\bo3"), Path::new(r"C:\bo3\source_data\a.gdt")), "source_data/a.gdt");
        assert_eq!(relative(Path::new(r"C:\bo3"), Path::new(r"D:\x\a.gdt")), r"D:\x\a.gdt");
    }

    const NEW_GDT: &[u8] = b"{
	\"fresh\" ( \"bulletweapon.gdf\" )
	{
		\"damage\" \"9\"
	}
}
";
    const NEW_GDTX: &[u8] = b"{
	\"fresh\" ( \"weapon-tech.gdf\" )
	{
		\"k\" \"1\"
	}
}
";

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("apex-watch-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "the test writes files into its own scratch folder")]
    fn ap_save_26_a_gdt_read_by_the_watcher_brings_the_gdtx_that_was_already_there() {
        let enc = GdtEncoding::for_code_page(1252);
        let dir = scratch("sidecar");
        let (gdt, gdtx) = (dir.join("new.gdt"), dir.join("new.gdtx"));
        std::fs::write(&gdt, NEW_GDT).unwrap();
        // Only the GDT changed: no .gdtx on disk, none read.
        let mut out = Reread::default();
        reread_into(&mut out, &gdt, enc);
        with_sidecars(&mut out, enc);
        assert_eq!(out.changed.len(), 1);
        // The .gdtx was dropped in first (nothing owned it); the GDT arriving now reads it too, once.
        std::fs::write(&gdtx, NEW_GDTX).unwrap();
        let mut out = Reread::default();
        reread_into(&mut out, &gdt, enc);
        with_sidecars(&mut out, enc);
        assert_eq!(out.changed.iter().map(|r| r.path.clone()).collect::<Vec<_>>(), vec![gdt.clone(), gdtx.clone()]);
        // A burst that brought both reads each once.
        let mut both = Reread::default();
        reread_into(&mut both, &gdt, enc);
        reread_into(&mut both, &gdtx, enc);
        with_sidecars(&mut both, enc);
        assert_eq!(both.changed.len(), 2);

        // Applied to a session that has never heard of the GDT: it arrives with its extension data.
        let mut store = crate::persist::test_store::store();
        let root = dir.clone();
        let (changes, deleted) = to_disk_batch(&store, &root, &out, &std::collections::HashMap::new());
        assert!(deleted.is_empty());
        store.apply_disk_batch(changes, &deleted);
        let id = store.find_gdt("new.gdt").expect("the new GDT");
        let sidecar = store.gdt(id).sidecar().expect("its .gdtx was read");
        assert_eq!(sidecar.blocks().len(), 1);
        assert_eq!(sidecar.blocks()[0].asset(), "fresh");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "the test writes files into its own scratch folder")]
    fn ap_data_31_a_burst_is_read_together_a_locked_file_is_asked_for_again_and_a_gone_one_is_a_deletion() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let enc = GdtEncoding::for_code_page(1252);
        let dir = scratch("burst");
        let mut paths = Vec::new();
        for i in 0..12 {
            let p = dir.join(format!("g{i}.gdt"));
            std::fs::write(&p, NEW_GDT).unwrap();
            paths.push(p);
        }
        // Another program is still writing one: it is held with no read sharing.
        let locked = &paths[3];
        let _held = std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(locked).unwrap();
        // One has gone since the event.
        std::fs::remove_file(&paths[7]).unwrap();
        let out = reread(&paths, enc);
        assert_eq!(out.unreadable, vec![locked.clone()], "retried by the caller, never read as empty");
        assert_eq!(out.deleted, vec![paths[7].clone()]);
        let read: Vec<&PathBuf> = out.changed.iter().map(|r| &r.path).collect();
        let want: Vec<&PathBuf> = paths.iter().filter(|p| *p != locked && **p != paths[7]).collect();
        assert_eq!(read, want, "the rest, in the order the burst named them");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "the test writes files into its own scratch folder")]
    fn ap_data_31_a_whole_burst_reaches_the_store_in_one_apply() {
        let enc = GdtEncoding::for_code_page(1252);
        let dir = scratch("apply");
        let paths: Vec<PathBuf> = (0..5)
            .map(|i| {
                let p = dir.join(format!("n{i}.gdt"));
                std::fs::write(&p, String::from_utf8_lossy(NEW_GDT).replace("fresh", &format!("fresh{i}"))).unwrap();
                p
            })
            .collect();
        let out = reread(&paths, enc);
        let mut store = crate::persist::test_store::store();
        let (changes, deleted) = to_disk_batch(&store, &dir, &out, &std::collections::HashMap::new());
        assert_eq!((changes.len(), deleted.len()), (5, 0), "one batch holds every file");
        let before = store.revision();
        store.apply_disk_batch(changes, &deleted);
        assert!((0..5).all(|i| store.find(&format!("fresh{i}")).is_some()), "all five arrived");
        assert!(store.revision() != before);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ap_save_fix_a_restored_backup_is_not_reloaded_as_another_programs_change() {
        use ap_files::{FileResult, GdtStamp, SaveResult, SaveStatus};
        let store = crate::persist::test_store::store();
        let root = Path::new(r"C:\bo3");
        let path = PathBuf::from(r"C:\bo3\source_data\a.gdt");
        let stamp = GdtStamp::of(b"{\r\n}\r\n", std::time::SystemTime::UNIX_EPOCH);
        // Restore previous version writes the backup through the save: its result is one more of Apex's own writes.
        let restored = SaveResult {
            files: vec![FileResult {
                path: path.clone(),
                status: SaveStatus::Saved,
                message: String::new(),
                detail: None,
                stamp: Some(stamp),
                backup_path: None,
                replaced: true,
                removed: false,
                changed_on_disk: false,
                conflicts: Vec::new(),
                problems: Vec::new(),
                splice: None,
            }],
        };
        let own: std::collections::HashMap<String, u128> =
            crate::persist::save::own_writes_of(&restored).into_iter().collect();
        let seen = Reread { changed: vec![Reindexed { path: path.clone(), stamp, assets: Vec::new() }], ..Reread::default() };
        let (changes, deleted) = to_disk_batch(&store, root, &seen, &own);
        assert!(changes.is_empty() && deleted.is_empty(), "the watcher would reload it over the status line");
        // Another program's write to the same file still reloads, under the GDT's own name.
        let theirs = GdtStamp::of(b"{\r\n}\r\n\r\n", std::time::SystemTime::UNIX_EPOCH);
        let other = Reread { changed: vec![Reindexed { path, stamp: theirs, assets: Vec::new() }], ..Reread::default() };
        let (changes, _) = to_disk_batch(&store, root, &other, &own);
        assert_eq!(changes[0].name, "source_data/a.gdt");
    }
}
