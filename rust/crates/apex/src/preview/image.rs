//! The image view (C# `ImagePreviewViewModel`, AP-PREV-09 to -12): an image asset's `baseImage` source decoded off the
//! UI thread and shown flat over an alpha checkerboard, with its channel pills and an info line; a stock image is its
//! helper-written cache. The material view's slots (AP-PREV-14 to -16) and the stock preparation (AP-PREV-02) live here
//! too: they share the decoder ([`ap_render::preview::image`]).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use ap_gdf::PropertyKind;
use ap_render::preview::compose::CancelFlag;
use titanium::preview_parts::{RenderImage, bgra_image};
use titanium::prelude::*;

use ap_render::preview::image::{self as image_load, ChannelMode, Loaded};
use super::pane::Pane;
use super::text;
use crate::guard::GuardedSpawn as _;

/// The image view's state.
#[derive(Default)]
pub struct ImageView {
    pub mode: ChannelMode,
    /// The user picked a mode (a stock normal map stops opening in N).
    pub chosen: bool,
    pub shown: Option<Arc<RenderImage>>,
    pub info: Option<SharedString>,
}

/// "W × H  ·  <path relative to the BO3 root>" (AP-PREV-09).
pub fn info_line(width: u32, height: u32, path: &std::path::Path, root: &std::path::Path) -> String {
    let p = path.to_string_lossy();
    let r = root.to_string_lossy();
    let rel = if !r.is_empty() && p.to_ascii_lowercase().starts_with(&r.to_ascii_lowercase()) { p[r.len()..].trim_start_matches(['\\', '/']).to_owned() } else { p.into_owned() };
    format!("{width} × {height}  ·  {rel}")
}

/// "W × H  ·  <DXGI format>  ·  stock cache".
pub fn stock_info_line(width: u32, height: u32, dxgi: Option<u32>) -> String {
    format!("{width} × {height}  ·  {}  ·  stock cache", dxgi.map(ap_render_data::assets::dxgi::name).unwrap_or_default())
}

/// A stored path as a message shows it: a GDT doubles every backslash (C# `PreviewText.Path`).
pub fn shown_path(stored: &str) -> String {
    stored.replace("\\\\", "\\")
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn to_image(l: &Loaded) -> Option<Arc<RenderImage>> {
    bgra_image(l.width, l.height, l.bgra.clone())
}

impl Pane {
    /// Starts the image's load (a newer one drops this one).
    pub(super) fn reload_image(&mut self, cancel: CancelFlag, cx: &mut Context<Self>) {
        if self.stock.is_some() {
            return self.after_stock(cancel.clone(), cx, move |p, cx| p.load_stock_image(cancel, cx));
        }
        let (raw, root) = {
            let doc = self.document.read(cx);
            let store = &doc.store;
            let raw = store.value(self.record, "baseImage").or_else(|| store.inherited_value(self.record, "baseImage")).unwrap_or_default().trim().to_owned();
            (raw, doc.root.clone())
        };
        if raw.is_empty() {
            return self.fail_image("No baseImage set.".into(), cx);
        }
        let Some(root) = root else { return self.fail_image("Image previews need the BO3 install.".into(), cx) };
        self.begin_loading(cx);
        let mode = self.image.as_ref().map(|i| i.mode).unwrap_or_default();
        let work = cx.guarded_spawn(move || {
            let path = image_load::resolve_image(&root, &raw).ok_or_else(|| format!("Source file not found: {}", shown_path(&raw)))?;
            let loaded = image_load::load(&path, mode, image_load::PREVIEW_SIZE).ok_or_else(|| format!("Could not decode {}.", file_name(&path)))?;
            let info = info_line(loaded.source_width, loaded.source_height, &path, &root);
            Ok::<_, String>((loaded, info))
        });
        self.image_result(work, cancel, cx);
    }

    fn load_stock_image(&mut self, cancel: CancelFlag, cx: &mut Context<Self>) {
        let Some(stock) = self.stock.clone() else { return };
        let Some(path) = stock.image_file(stock.name()) else {
            return self.fail_image("This image can't be previewed: the helper made no cache of it (cube, volume and array images aren't cached).".into(), cx);
        };
        if let Some(view) = &mut self.image
            && !view.chosen
            && image_load::is_normal_cache(&path)
        {
            view.mode = ChannelMode::NormalZ;
        }
        let mode = self.image.as_ref().map(|i| i.mode).unwrap_or_default();
        self.begin_loading(cx);
        let work = cx.guarded_spawn(move || {
            let loaded = image_load::load(&path, mode, image_load::PREVIEW_SIZE).ok_or_else(|| format!("Could not decode {}.", file_name(&path)))?;
            let info = stock_info_line(loaded.source_width, loaded.source_height, loaded.dxgi);
            Ok::<_, String>((loaded, info))
        });
        self.image_result(work, cancel, cx);
    }

    fn image_result(&mut self, work: Task<Option<Result<(Loaded, String), String>>>, cancel: CancelFlag, cx: &mut Context<Self>) {
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                p.end_loading();
                match result {
                    Some(Ok((loaded, info))) => {
                        p.error = None;
                        if let Some(view) = &mut p.image {
                            view.shown = to_image(&loaded);
                            view.info = Some(info.into());
                        }
                        cx.notify();
                    }
                    Some(Err(e)) => p.fail_image(e, cx),
                    None => p.fail_image(text::FAILED.into(), cx),
                }
            })
            .ok();
        }));
    }

    fn fail_image(&mut self, error: String, cx: &mut Context<Self>) {
        self.end_loading();
        if let Some(view) = &mut self.image {
            view.shown = None;
            view.info = None;
        }
        self.error = Some(error);
        cx.notify();
    }

    /// A channel pill: clicking the one that's on keeps it on; another mode projects again (no decode).
    pub(super) fn set_channel(&mut self, mode: ChannelMode, cx: &mut Context<Self>) {
        let Some(view) = &mut self.image else { return };
        view.chosen = true;
        if view.mode != mode {
            view.mode = mode;
            self.reload(cx);
        }
        cx.notify();
    }

    /// Runs `then` once a stock asset's caches are written (the helper's first view, "Preparing preview (first view
    /// only)…"), or shows the helper's line (AP-PREV-02).
    pub(super) fn after_stock(&mut self, cancel: CancelFlag, cx: &mut Context<Self>, then: impl FnOnce(&mut Pane, &mut Context<Pane>) + 'static) {
        let Some(stock) = self.stock.clone() else { return then(self, cx) };
        if !stock.needs_helper() {
            self.loading_text = text::LOADING.into();
            return then(self, cx);
        }
        self.loading_text = ap_stock::PREPARING_TEXT.into();
        self.begin_loading(cx);
        let token = ap_stock::CancelToken::new();
        let work = cx.guarded_spawn(move || stock.ensure(&token));
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                p.loading_text = text::LOADING.into();
                match result {
                    Some(Ok(None)) => then(p, cx),
                    Some(Ok(Some(problem))) => {
                        p.end_loading();
                        p.error = Some(problem);
                        cx.notify();
                    }
                    Some(Err(_)) => {}
                    None => {
                        p.end_loading();
                        p.error = Some(text::FAILED.into());
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    // ── Material slots (AP-PREV-14 to -16) ───────────────────────────────────────────────────────────────────────

    /// The slots a material fills now: (key, label, image name), shading maps first.
    fn filled_slots(&self, cx: &App) -> Vec<(String, String, String)> {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let manifest = self.stock.as_ref().and_then(|s| s.manifest_fields());
        let type_name = store.record(self.record).type_name().to_owned();
        let schema = store.schema(&type_name).or_else(|| store.schema("material")).cloned();
        let Some(schema) = schema else { return Vec::new() };
        let value = |k: &str| -> String {
            match &manifest {
                Some(m) => m.iter().find(|(mk, _)| mk.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone()).unwrap_or_default(),
                None => store.value(self.record, k).or_else(|| store.inherited_value(self.record, k)).unwrap_or_default().to_owned(),
            }
        };
        let filled: Vec<(String, String, String)> = schema
            .properties
            .iter()
            .filter(|p| p.kind == PropertyKind::AssetRef && p.ref_type.eq_ignore_ascii_case("image"))
            .map(|p| (p.key.clone(), p.label.clone(), value(&p.key).trim().to_owned()))
            .filter(|(_, _, v)| !v.is_empty())
            .collect();
        super::slots::ordered(filled)
    }

    /// Brings the slots to what the material names, in place: an unchanged (key, image) keeps its thumbnail; only new
    /// or changed references decode; a dropped slot's load is cancelled.
    pub(super) fn sync_slots(&mut self, cx: &mut Context<Self>) -> usize {
        let filled = self.filled_slots(cx);
        let root = self.document.read(cx).root.clone();
        let plan = super::slots::sync(&mut self.slots, &filled);
        for i in plan {
            self.load_slot(i, root.clone(), cx);
        }
        filled.len()
    }

    fn load_slot(&mut self, i: usize, root: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        let (name, cancel) = {
            let s = &self.slots[i];
            (s.name.clone(), s.cancel.clone())
        };
        let stock_file = self.stock.as_ref().and_then(|s| s.image_file(&name));
        let store = &self.document.read(cx).store;
        let image = store.find_typed("image", &name);
        let raw = image.map(|id| store.value(id, "baseImage").or_else(|| store.inherited_value(id, "baseImage")).unwrap_or_default().trim().to_owned());
        let slot = &mut self.slots[i];
        slot.can_open = image.is_some();
        enum Source {
            Stock(std::path::PathBuf),
            Raw(String, std::path::PathBuf),
        }
        let source = match (stock_file, raw, root) {
            (Some(f), _, _) => {
                slot.status = "stock image".into();
                Source::Stock(f)
            }
            (None, None, _) => {
                slot.status = if slot.can_open { String::new() } else { "not in any loaded GDT".into() };
                return;
            }
            (None, Some(raw), Some(root)) => Source::Raw(raw, root),
            // Offline: the pane shows one line, not the slots.
            (None, Some(_), None) => return,
        };
        let work = cx.guarded_spawn(move || match source {
            Source::Stock(path) => {
                let mode = if image_load::is_normal_cache(&path) { ChannelMode::NormalZ } else { ChannelMode::Rgba };
                image_load::load(&path, mode, image_load::THUMBNAIL_SIZE).ok_or("can't decode")
            }
            Source::Raw(raw, root) => {
                if raw.is_empty() {
                    return Err("source file not found");
                }
                let path = image_load::resolve_image(&root, &raw).ok_or("source file not found")?;
                image_load::load(&path, ChannelMode::Rgba, image_load::THUMBNAIL_SIZE).ok_or("can't decode")
            }
        });
        let key = (slot.key.clone(), slot.name.clone());
        slot.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Some(slot) = p.slots.iter_mut().find(|s| (s.key.clone(), s.name.clone()) == key) else { return };
                match result {
                    Some(Ok(l)) => {
                        slot.thumb = to_image(&l);
                        slot.status = format!("{}×{}", l.source_width, l.source_height);
                    }
                    Some(Err(why)) => slot.status = why.into(),
                    None => slot.status = "can't load".into(),
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_09_the_info_line_is_relative_to_the_install() {
        let root = std::path::Path::new("C:\\BO3");
        assert_eq!(info_line(512, 256, std::path::Path::new("C:\\bo3\\texture_assets\\a.tif"), root), "512 × 256  ·  texture_assets\\a.tif");
        assert_eq!(info_line(1, 2, std::path::Path::new("D:\\x.png"), root), "1 × 2  ·  D:\\x.png");
        assert!(stock_info_line(4, 4, Some(71)).ends_with("  ·  stock cache"));
    }

    #[test]
    fn ap_prev_11_a_gdt_doubled_backslash_is_shown_single() {
        assert_eq!(format!("Source file not found: {}", shown_path("texture_assets\\\\guns\\\\a.tif")), "Source file not found: texture_assets\\guns\\a.tif");
    }
}
