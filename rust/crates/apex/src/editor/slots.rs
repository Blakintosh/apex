//! Material slots (AP-PROP-21, -22, AP-LINE-12..16): a model's skinOverride laid out by the model's surfaces, and the
//! suggestion lists of file-list and bone fields (AP-PROP-19, -59..62). The disk reads run in the background
//! (`files`); this wires them to the editors.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use ap_gdf::PropertyDef;
use ap_model::lines::{self, LineShape};
use titanium::prelude::*;

use ap_render::preview::image::{self as image_load, ChannelMode};
use super::widgets::{FieldKind, Widget, kind_dot, kind_of, suggestions};
use super::{AssetEditor, EditorEvent, files, ref_exists, values};
use crate::guard::GuardedSpawn as _;

/// The xmodel's model files, as the deffile names its LODs.
pub const MODEL_KEYS: [&str; 8] =
    ["filename", "mediumLod", "lowLod", "lowestLod", "lod4File", "lod5File", "lod6File", "lod7File"];

/// What a bone suggestion list says when the model has none (AP-PROP-62).
pub const NO_BONES: &str = "No bones to offer";
/// What a surface suggestion list says when the model file has none (AP-PROP-62).
pub const NO_SURFACES: &str = "No materials in the model file";

/// The source file of `material`'s colour map: its `colorMap` image's `baseImage`, each from the asset or the nearest
/// parent that sets it. A `$` value is a game-supplied image with no source (C# `MaterialThumbnail.ColorMapRaw`).
pub fn colour_map_raw(store: &ap_model::store::AssetStore, material: &str) -> Option<String> {
    let field = |id, key: &str| {
        let value = store.value(id, key).or_else(|| store.inherited_value(id, key)).unwrap_or_default();
        let value = value.trim().to_owned();
        (!value.is_empty()).then_some(value)
    };
    let image = field(store.find_typed("material", material)?, "colorMap")?;
    if image.starts_with('$') {
        return None;
    }
    field(store.find_typed("image", &image)?, "baseImage")
}

/// The slots of a model: one per surface in name order, each with its line if one overrides it (the first line wins).
/// A line for a surface the model lacks overrides nothing, so it has no slot, as in APE; the value keeps it (AP-LINE-12).
pub fn slots(items: &[&str], surfaces: &[String], exists: &dyn Fn(&str) -> bool) -> Vec<Slot> {
    let mut used = vec![false; items.len()];
    let mut out = Vec::with_capacity(surfaces.len());
    let slot = |surface: &str, replacement: Option<&str>| {
        let replacement = replacement.map(str::trim).filter(|r| !r.is_empty()).map(|r| SharedString::from(r.to_owned()));
        let drawn = replacement.as_deref().unwrap_or(surface);
        Slot {
            surface: surface.to_owned().into(),
            exists: !drawn.eq_ignore_ascii_case("nodraw") && exists(drawn),
            replacement,
        }
    };
    for surface in surfaces {
        let at = items
            .iter()
            .enumerate()
            .position(|(k, line)| !used[k] && lines::split_pair(line).0.eq_ignore_ascii_case(surface));
        out.push(match at {
            Some(k) => {
                used[k] = true;
                slot(surface, Some(lines::split_pair(items[k]).1))
            }
            None => slot(surface, None),
        });
    }
    out
}

/// The lines after a slot's override changed: its line replaced, or removed (the model's material again); a surface
/// overridden for the first time puts its line after the existing ones (AP-LINE-16).
pub fn apply(items: &[&str], surface: &str, replacement: Option<&str>) -> Vec<String> {
    let at = items.iter().position(|line| lines::split_pair(line).0.eq_ignore_ascii_case(surface));
    let mut out: Vec<String> = items.iter().map(|l| (*l).to_owned()).collect();
    match (at, replacement) {
        (Some(k), Some(r)) => out[k] = lines::join_pair(surface, r),
        (Some(k), None) => {
            out.remove(k);
        }
        (None, Some(r)) => out.push(lines::join_pair(surface, r)),
        (None, None) => {}
    }
    out
}

impl AssetEditor {
    /// Reads the surfaces of the model files row `i`'s xmodel names (its LODs too) in the background; once they are
    /// known the row becomes a list of slots. Without a readable model it stays a list of lines.
    pub(super) fn load_surfaces(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.document.read(cx).root.clone() else { return };
        let model_files = self.model_files(cx);
        if self.surfaces_for.get(&i) == Some(&model_files) {
            return;
        }
        self.surfaces_for.insert(i, model_files.clone());
        let read = cx.guarded_spawn(move || {
            let mut names: Vec<String> = Vec::new();
            for f in model_files {
                if let Some(found) = files::model_file(&f, &root).and_then(|path| files::surfaces_of(&path)) {
                    names.extend(found);
                }
            }
            names.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
            names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
            names
        });
        cx.spawn_in(window, async move |this, cx| {
            let names = read.await.unwrap_or_default();
            this.update_in(cx, |e, window, cx| e.surfaces_loaded(i, names, window, cx)).ok();
        })
        .detach();
    }

    fn surfaces_loaded(&mut self, i: usize, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let had = self.surfaces.contains_key(&i);
        if names.is_empty() {
            if had {
                // The model can't be read any more: back to the lines as the value holds them.
                self.surfaces.remove(&i);
                self.links = None;
                self.inspector_gen += 1;
                self.widgets.remove(&i);
                self.ensure_widget(i, window, cx);
                cx.notify();
            }
            return;
        }
        self.surfaces.insert(i, names);
        // The Inspector's Uses follow the slots now: drop the list made from the bare value.
        self.links = None;
        self.inspector_gen += 1;
        if !matches!(self.widgets.get(&i), Some(Widget::Slots(_))) {
            self.make_slots(i, window, cx);
        } else {
            self.sync_widget(i, window, cx);
        }
        cx.notify();
    }

    /// Row `i`'s slots from its value and the model's surfaces.
    pub(super) fn slots_of(&self, i: usize, value: &str, cx: &App) -> Vec<Slot> {
        let Some(surfaces) = self.surfaces.get(&i) else { return Vec::new() };
        let doc = self.document.read(cx);
        let exists = |name: &str| ref_exists(&doc.store, "material", name) || doc.shipped.contains("material", name);
        slots(&lines::items(value), surfaces, &exists)
    }

    /// Row `i`'s problem once its model's surfaces are read: the overrides it shows whose material isn't there, worded
    /// as `lines::problem` words it. A line for a surface the model lacks has no slot, so it is no problem here, though
    /// the validator (which reads no model) still counts it. `None` until the surfaces are in.
    pub(super) fn slots_problem(&self, i: usize, cx: &App) -> Option<Option<String>> {
        self.surfaces.get(&i)?;
        let missing: Vec<String> = self
            .slots_of(i, &self.states[i].value, cx)
            .into_iter()
            .filter(|s| !s.exists && !s.hidden())
            .filter_map(|s| s.replacement.map(|r| r.to_string()))
            .collect();
        Some(match missing.as_slice() {
            [] => None,
            [one] => Some(format!("No material named ‘{one}’")),
            _ => Some(format!("{} materials not found: {}", missing.len(), missing.join(", "))),
        })
    }

    fn make_slots(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let label = self.form.props[i].def.label.clone();
        let document = self.document.clone();
        let source: RefSource = Rc::new(move |q, _, cx| Task::ready(suggestions(&document.read(cx).store, "material", &q)));
        let initial = self.slots_of(i, &self.states[i].value.clone(), cx);
        let list = cx.new(|cx| SlotList::new(label, kind_dot("material"), source, initial, cx));
        let sub = cx.subscribe_in(&list, window, move |this: &mut Self, _, event: &SlotEvent, window, cx| match event {
            SlotEvent::Set { surface, replacement } => {
                let value = this.states[i].value.clone();
                let next = apply(&lines::items(&value), surface, replacement.as_deref());
                let composed = lines::compose(&next, &value, LineShape::SkinOverride);
                this.write(i, Some(composed), false, window, cx);
            }
            SlotEvent::Open(name) => {
                if let Some(id) = this.document.read(cx).store.find_typed("material", name) {
                    cx.emit(EditorEvent::Open(id));
                }
            }
        });
        self._subscriptions.push(sub);
        self.widgets.insert(i, Widget::Slots(list));
        self.sync_widget(i, window, cx);
    }

    /// A suggest field's source (AP-PROP-62): the files of its folder, or the bones of its model. Also whether the
    /// install it reads from is there, and what the list is made from (a bone field's model file), so it can be
    /// loaded again when that moves.
    pub(super) fn suggest_source(&self, def: &PropertyDef, cx: &App) -> (Option<SuggestSource>, bool, String) {
        let doc = self.document.read(cx);
        let Some(root) = doc.root.clone() else { return (None, false, String::new()) };
        match kind_of(def) {
            FieldKind::FileList => {
                (Some(files_suggest(root, def)), true, String::new())
            }
            FieldKind::Bone => self.bones_source(def, cx),
            _ => (None, false, String::new()),
        }
    }

    /// The xmodel's model files its deffile names (its LODs too), distinct, in key order.
    pub(super) fn model_files(&self, cx: &App) -> Vec<String> {
        let effective = self.document.read(cx).store.effective_values(self.id);
        let mut model_files: Vec<String> = Vec::new();
        for key in MODEL_KEYS {
            if let Some(v) = effective.iter().find(|(k, _)| ap_gdt::edits::eq_ignore_case(k, key)).map(|(_, v)| v.trim())
                && !v.is_empty()
                && !model_files.iter().any(|f| f.eq_ignore_ascii_case(v))
            {
                model_files.push(v.to_owned());
            }
        }
        model_files
    }

    /// The bones of the model a bone field (or a tag list) reads, and the file they were made from (AP-PROP-62).
    pub(super) fn bones_source(&self, def: &PropertyDef, cx: &App) -> (Option<SuggestSource>, bool, String) {
        let Some(root) = self.document.read(cx).root.clone() else { return (None, false, String::new()) };
        let path = self.model_file_for(def, &root, cx);
        let made_from = path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        (Some(bones_suggest(path)), true, made_from)
    }

    /// The surface materials of the xmodel's `filename` model, offered to a skinOverride pair's surface box
    /// (AP-PROP-19, -59), and the file they were made from.
    pub(super) fn surfaces_source(&self, cx: &App) -> (Option<SuggestSource>, bool, String) {
        let Some(root) = self.document.read(cx).root.clone() else { return (None, false, String::new()) };
        let effective = self.document.read(cx).store.effective_values(self.id);
        let file = effective
            .iter()
            .find(|(k, _)| ap_gdt::edits::eq_ignore_case(k, "filename"))
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let path = file.and_then(|f| files::model_file(&f, &root));
        let made_from = path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        (Some(surfaces_suggest(path)), true, made_from)
    }

    /// The suggest column of a line list: tags offer the model's bones, a skinOverride pair's surface its surfaces.
    fn column_source(&self, def: &PropertyDef, shape: LineShape, cx: &App) -> Option<(Option<SuggestSource>, bool, String)> {
        match shape {
            LineShape::Bone => Some(self.bones_source(def, cx)),
            LineShape::SkinOverride => Some(self.surfaces_source(cx)),
            _ => None,
        }
    }

    /// A line list's editors per column (AP-LINE-03): material references, suggest columns for tags and surfaces.
    pub(super) fn line_editors(&mut self, i: usize, def: &PropertyDef, shape: LineShape, cx: &App) -> Vec<ItemEditor> {
        let suggest = self.column_source(def, shape, cx).map(|(source, available, made_from)| {
            self.suggest_for.insert(i, made_from);
            ItemEditor::Suggest { source, available }
        });
        let (bones, surfaces) = if shape == LineShape::Bone { (suggest, None) } else { (None, suggest) };
        super::widgets::item_editors(shape, &self.document, bones, surfaces)
    }

    /// The suggest column's source again, when what it was made from moved (a different model).
    pub(super) fn line_column_source(
        &mut self,
        i: usize,
        def: &PropertyDef,
        shape: LineShape,
        cx: &App,
    ) -> Option<(Option<SuggestSource>, bool)> {
        let (source, available, made_from) = self.column_source(def, shape, cx)?;
        let moved = self.suggest_for.insert(i, made_from.clone()) != Some(made_from);
        moved.then_some((source, available))
    }

    /// Starts the colour-map swatch of every slot that has none loaded for what draws there (AP-LINE-13). A newer
    /// answer for a name supersedes an older one; a material without a colour map has no swatch.
    pub(super) fn load_thumbs(&mut self, i: usize, slots: &[Slot], window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.document.read(cx).root.clone() else { return };
        for slot in slots.iter().filter(|s| !s.hidden()) {
            let name = slot.drawn().to_string();
            let key = name.to_lowercase();
            let Some(raw) = colour_map_raw(&self.document.read(cx).store, &name) else {
                self.thumbs.remove(&key);
                continue;
            };
            if self.thumbs.get(&key).is_some_and(|(held, _)| *held == raw) || !self.thumbs_loading.insert((key.clone(), raw.clone())) {
                continue;
            }
            let (root, wanted) = (root.clone(), raw.clone());
            let work = cx.guarded_spawn(move || {
                let path = image_load::resolve_image(&root, &wanted)?;
                image_load::load(&path, ChannelMode::Rgba, image_load::THUMBNAIL_SIZE)
            });
            cx.spawn_in(window, async move |this, cx| {
                let loaded = work.await.flatten();
                this.update_in(cx, |e, window, cx| {
                    e.thumbs_loading.remove(&(key.clone(), raw.clone()));
                    let image = loaded.and_then(|l| titanium::preview_parts::bgra_image(l.width, l.height, l.bgra));
                    e.thumbs.insert(key, (raw, image));
                    e.sync_widget(i, window, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// The swatches loaded so far, by lower-case material name.
    pub(super) fn thumbs_shown(&self) -> std::collections::HashMap<String, Arc<titanium::preview_parts::RenderImage>> {
        self.thumbs.iter().filter_map(|(k, (_, image))| image.clone().map(|image| (k.clone(), image))).collect()
    }

    /// The model file a bone field reads: its first model key with a value names an xmodel asset (its `filename`) or a
    /// model file.
    fn model_file_for(&self, def: &PropertyDef, root: &std::path::Path, cx: &App) -> Option<PathBuf> {
        let store = &self.document.read(cx).store;
        let effective = store.effective_values(self.id);
        let value_of = |key: &str| {
            effective
                .iter()
                .find(|(k, _)| ap_gdt::edits::eq_ignore_case(k, key))
                .map(|(_, v)| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        bone_model_file(store, &value_of, def, root)
    }
}

/// The model file a bone field reads, given the value of a key on the asset it is on: the first model key with a value
/// names an xmodel asset (its `filename`) or a model file (AP-PROP-62).
pub(crate) fn bone_model_file(
    store: &ap_model::store::AssetStore,
    value_of: &dyn Fn(&str) -> Option<String>,
    def: &PropertyDef,
    root: &std::path::Path,
) -> Option<PathBuf> {
    let model = def.model_keys.iter().find_map(|key| value_of(key))?;
    let from_asset = store.find_typed("xmodel", &model).and_then(|id| {
        store
            .effective_values(id)
            .iter()
            .find(|(k, _)| ap_gdt::edits::eq_ignore_case(k, "filename"))
            .map(|(_, v)| v.clone())
            .and_then(|file| files::model_file(&file, root))
    });
    from_asset.or_else(|| files::model_file(&model, root))
}

/// The files of a file-list field's folder, read in the background (AP-PROP-62).
pub(crate) fn files_suggest(root: PathBuf, def: &PropertyDef) -> SuggestSource {
    let def = def.clone();
    let empty = SharedString::from(format!("No files in {}", values::root_name(&def)));
    Rc::new(move |_, cx| {
        let (def, root, empty) = (def.clone(), root.clone(), empty.clone());
        let work = cx.guarded_spawn(move || Suggested {
            items: files::list_files(&root, &def).into_iter().map(Into::into).collect(),
            empty,
        });
        cx.spawn(async move |_| work.await.unwrap_or_default())
    })
}

/// The bones of `path`'s model, read in the background (AP-PROP-62).
pub(crate) fn bones_suggest(path: Option<PathBuf>) -> SuggestSource {
    Rc::new(move |_, cx| {
        let path = path.clone();
        let work = cx.guarded_spawn(move || {
            let items = path.and_then(|p| files::bones_of(&p)).unwrap_or_default();
            Suggested { items: items.into_iter().map(Into::into).collect(), empty: NO_BONES.into() }
        });
        cx.spawn(async move |_| work.await.unwrap_or_default())
    })
}

/// The surface materials of `path`'s model, read in the background (AP-PROP-62).
pub(crate) fn surfaces_suggest(path: Option<PathBuf>) -> SuggestSource {
    Rc::new(move |_, cx| {
        let path = path.clone();
        let work = cx.guarded_spawn(move || {
            let items = path.and_then(|p| files::surfaces_of(&p)).unwrap_or_default();
            Suggested { items: items.into_iter().map(Into::into).collect(), empty: NO_SURFACES.into() }
        });
        cx.spawn(async move |_| work.await.unwrap_or_default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exists(name: &str) -> bool {
        name != "ghost"
    }

    #[test]
    fn ap_line_12_every_surface_is_a_slot_with_its_line_and_lines_for_other_surfaces_have_none() {
        let surfaces = vec!["mtl_body".to_owned(), "mtl_glass".to_owned()];
        let items = ["mtl_glass mtl_clear", "mtl_lost ghost", "mtl_glass mtl_other"];
        let out = slots(&items, &surfaces, &exists);
        assert_eq!(out.len(), 2, "mtl_lost and the second mtl_glass line override nothing");
        assert_eq!((out[0].surface.as_ref(), out[0].replacement.clone()), ("mtl_body", None));
        assert_eq!(out[1].replacement.as_deref(), Some("mtl_clear"), "the first line wins");
        // Changing a slot leaves the lines it doesn't show in the value.
        assert_eq!(apply(&items, "mtl_body", Some("nodraw")).len(), 4);
    }

    #[test]
    fn a_hidden_slot_has_nothing_to_open() {
        let out = slots(&["mtl_body nodraw"], &["mtl_body".to_owned()], &exists);
        assert!(out[0].hidden() && !out[0].exists);
    }

    #[test]
    fn ap_line_13_a_slot_is_missing_when_what_draws_there_is_not_an_asset() {
        let out = slots(&["mtl_body ghost"], &["mtl_body".to_owned()], &exists);
        assert!(!out[0].exists);
        let out = slots(&[], &["ghost".to_owned()], &exists);
        assert!(!out[0].exists, "the model's own material counts too");
    }

    #[test]
    fn ap_line_16_overriding_appends_and_resetting_removes_the_line() {
        let items = ["mtl_a x", "mtl_b y"];
        assert_eq!(apply(&items, "mtl_c", Some("z")), ["mtl_a x", "mtl_b y", "mtl_c z"]);
        assert_eq!(apply(&items, "MTL_A", Some("nodraw")), ["MTL_A nodraw", "mtl_b y"]);
        assert_eq!(apply(&items, "mtl_a", None), ["mtl_b y"]);
        assert_eq!(apply(&items, "mtl_q", None), ["mtl_a x", "mtl_b y"]);
    }

    #[test]
    fn ap_line_13_a_swatch_is_the_colour_map_of_the_material_read_through_its_parents() {
        use crate::test_assets::{derived, root, store};
        let blocks = [
            root("mtl_a", "material", &[("colorMap", "i_a_c")]),
            derived("mtl_b", "mtl_a", &[]),
            root("i_a_c", "image", &[("baseImage", "texture_assets/a.tif")]),
            root("mtl_game", "material", &[("colorMap", "$white")]),
            root("mtl_none", "material", &[]),
            root("mtl_lost", "material", &[("colorMap", "i_lost")]),
        ];
        let store = store(&blocks, &[]);
        assert_eq!(colour_map_raw(&store, "mtl_a").as_deref(), Some("texture_assets/a.tif"));
        assert_eq!(colour_map_raw(&store, "MTL_B").as_deref(), Some("texture_assets/a.tif"), "a parent's colour map counts");
        assert_eq!(colour_map_raw(&store, "mtl_game"), None, "a game-supplied image has no source file");
        assert_eq!(colour_map_raw(&store, "mtl_none"), None);
        assert_eq!(colour_map_raw(&store, "mtl_lost"), None, "an image that is not loaded has none");
        assert_eq!(colour_map_raw(&store, "nodraw"), None);
    }

    #[test]
    fn ap_prop_62_the_empty_texts_of_the_suggest_lists() {
        assert_eq!(NO_BONES, "No bones to offer");
        assert_eq!(NO_SURFACES, "No materials in the model file");
    }
}
