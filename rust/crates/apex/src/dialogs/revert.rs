//! The Explorer's file and revert commands APE users reach for (issue #1): Show in File Explorer, Copy GDT path,
//! Revert to saved, Remove all overrides and Reset to defaults. Each acts on the rows it was given (the selection, or
//! the GDT row's assets). The value changes are one undo step per asset; the two that throw values away ask first.

use ap_model::record::{GdtId, RecordId};
use titanium::message::{Choice, Message};
use titanium::prelude::*;

use crate::workbench::Workbench;

impl Workbench {
    /// The GDT files behind `ids` (or the GDT `gdt`), each once, that exist on disk.
    fn gdt_paths(&self, ids: &[RecordId], gdt: Option<GdtId>, cx: &App) -> Vec<std::path::PathBuf> {
        let Some(doc) = &self.document else { return Vec::new() };
        let store = &doc.read(cx).store;
        let mut gdts: Vec<GdtId> = gdt.into_iter().collect();
        gdts.extend(ids.iter().map(|&id| store.record(id).gdt()));
        let mut paths: Vec<std::path::PathBuf> = Vec::new();
        for g in gdts {
            if let Some(p) = store.gdt(g).path()
                && !paths.iter().any(|q| q == p)
            {
                paths.push(p.to_path_buf());
            }
        }
        paths
    }

    /// Show in File Explorer: the GDT's folder opens with the file selected (the first, for several).
    pub(crate) fn show_in_file_explorer(&mut self, ids: &[RecordId], gdt: Option<GdtId>, window: &mut Window, cx: &mut Context<Self>) {
        match self.gdt_paths(ids, gdt, cx).first() {
            Some(path) => cx.reveal_path(path),
            None => self.alert("Not saved yet", "This GDT has no file yet: save it first.".to_owned(), window, cx),
        }
    }

    /// Copy GDT path: the files' full paths, one a line.
    pub(crate) fn copy_gdt_paths(&mut self, ids: &[RecordId], gdt: Option<GdtId>, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.gdt_paths(ids, gdt, cx).iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
            self.set_note(if paths.len() == 1 { "Copied the GDT's path".into() } else { format!("Copied {} GDT paths", paths.len()).into() }, cx);
        }
    }

    /// Changes `ids` through `change` (each asset's own undo step), then brings open editors and the Explorer up to
    /// date and says how many values changed.
    fn change_each(
        &mut self,
        ids: &[RecordId],
        change: impl Fn(&mut ap_model::store::AssetStore, RecordId) -> usize,
        done: impl Fn(usize, usize) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<RecordId> = ids.to_vec();
        let Some(counts) = self.edit(cx, |s| ids.iter().map(|&id| change(s, id)).collect::<Vec<usize>>()) else { return };
        let (values, assets) = (counts.iter().sum::<usize>(), counts.iter().filter(|&&n| n > 0).count());
        for id in &ids {
            if let Some(editor) = self.editors.get(id).cloned() {
                editor.update(cx, |e, cx| e.store_changed(window, cx));
            }
        }
        self.follow_store(cx);
        self.set_note(done(values, assets).into(), cx);
    }

    /// Revert to saved: every value changed this session goes back (Undo all changes, for each asset).
    pub(crate) fn revert_to_saved(&mut self, ids: &[RecordId], window: &mut Window, cx: &mut Context<Self>) {
        let now = crate::clock::now();
        self.change_each(
            ids,
            |s, id| s.undo_all(id, now),
            |n, a| if n == 0 { "Nothing to revert".to_owned() } else { format!("Reverted {} on {}", values(n), assets(a)) },
            window,
            cx,
        );
    }

    /// Remove all overrides…: a derived asset inherits every value from its parent again. Asks first.
    pub(crate) fn remove_overrides(&mut self, ids: &[RecordId], window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else { return };
        let store = &doc.read(cx).store;
        let derived: Vec<RecordId> = ids.iter().copied().filter(|&id| store.record(id).parent().is_some()).collect();
        if derived.is_empty() {
            return self.alert("Nothing to remove", "Only a derived asset has overrides: it isn't derived from another asset.".to_owned(), window, cx);
        }
        let count: usize = derived.iter().map(|&id| store.values(id).len()).sum();
        let what = if derived.len() == 1 { store.record(derived[0]).name().to_owned() } else { assets(derived.len()) };
        let text = format!("{what} gives up {} of its own and takes every value from its parent. You can undo this.", values(count));
        let me = cx.entity();
        Message::new("Remove all overrides?", text).confirm("Remove overrides").destructive().open(window, cx, move |choice, window, cx| {
            if choice == Choice::Primary {
                let derived = derived.clone();
                me.update(cx, |b, cx| {
                    let now = crate::clock::now();
                    b.change_each(&derived, |s, id| s.remove_overrides(id, now), |n, a| format!("Removed {} on {}", overrides(n), assets(a)), window, cx);
                });
            }
        });
    }

    /// Reset to defaults…: every property goes to its deffile default. Asks first.
    pub(crate) fn reset_to_defaults(&mut self, ids: &[RecordId], window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else { return };
        let store = &doc.read(cx).store;
        let what = if ids.len() == 1 { store.record(ids[0]).name().to_owned() } else { assets(ids.len()) };
        let text = format!("Every property of {what} goes back to its deffile's default. You can undo this.");
        let (me, ids) = (cx.entity(), ids.to_vec());
        Message::new("Reset to defaults?", text).confirm("Reset").destructive().open(window, cx, move |choice, window, cx| {
            if choice == Choice::Primary {
                let ids = ids.clone();
                me.update(cx, |b, cx| {
                    let now = crate::clock::now();
                    b.change_each(&ids, |s, id| s.reset_to_defaults(id, now), |n, a| {
                        if n == 0 { "Already at the defaults".to_owned() } else { format!("Reset {} on {}", values(n), assets(a)) }
                    }, window, cx);
                });
            }
        });
    }
}

fn values(n: usize) -> String {
    crate::workbench::plural(n, "value")
}

fn overrides(n: usize) -> String {
    crate::workbench::plural(n, "override")
}

fn assets(n: usize) -> String {
    crate::workbench::plural(n, "asset")
}
