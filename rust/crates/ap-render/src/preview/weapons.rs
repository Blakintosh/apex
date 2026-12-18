//! The weapons that play an xanim as a viewmodel anim (C# `WeaponViewmodelLookup`, AP-PREV-23): their view gun, the
//! tag it hangs from, their attached view models and their viewhands. Weapons name their viewmodel anims (`idleAnim`,
//! `reloadAnim`, …); an anim no weapon names is matched through its siblings, the anims exported against the same
//! skeleton file.
//!
//! The install's GDTs under `source_data` are indexed once per session (only files holding weapon or xanim entries are
//! parsed; derived entries resolve through parents in those files). The editor's own view lies over it ([`LiveDefs`]):
//! weapons and anims it holds with unsaved or inherited changes replace their disk definitions, and a definition the
//! editor no longer holds under that name (deleted, renamed) is dropped, so references removed in the editor are gone
//! from the preview too.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ap_gdt::encoding::GdtEncoding;
use ap_render_data::assets::gdt::{GdtEntry, parse_gdt};

use super::setup::{AssocSource, Candidate};

/// A model attached to the view gun (`attachViewModelN` at `attachViewModelTagN`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewmodelAttachment {
    pub model: String,
    pub tag: String,
}

/// What a weapon puts on screen with its viewmodel anims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeaponViewmodel {
    pub weapon: String,
    pub gun_model: String,
    /// The hands tag the gun hangs from when its root isn't shared with the anim skeleton (`viewmodelTag`; blank is
    /// the game's default, `tag_weapon`).
    pub gun_tag: String,
    pub attachments: Vec<ViewmodelAttachment>,
    /// How the weapon was found, for the caption.
    pub via: String,
    /// The weapon's viewhands (`handModel`).
    pub hands: Option<String>,
}

impl WeaponViewmodel {
    /// A weapon's view gun, tag, attachments and hands from its values (`value`: a key's value, "" when unset).
    pub fn from_values(weapon: &str, gun: &str, value: &dyn Fn(&str) -> String, via: &str) -> WeaponViewmodel {
        let mut attachments: Vec<ViewmodelAttachment> = Vec::new();
        for i in 1..=16 {
            let model = value(&format!("attachViewModel{i}")).trim().to_owned();
            let tag = value(&format!("attachViewModelTag{i}")).trim().to_owned();
            // One model per tag: later entries on the same tag are alternatives (the ADS variant of a scope).
            if !model.is_empty() && !tag.is_empty() && !attachments.iter().any(|a| a.tag.eq_ignore_ascii_case(&tag)) {
                attachments.push(ViewmodelAttachment { model, tag });
            }
        }
        let gun_tag = value("viewmodelTag").trim().to_owned();
        let hands = value("handModel").trim().to_owned();
        WeaponViewmodel {
            weapon: weapon.to_owned(),
            gun_model: gun.to_owned(),
            gun_tag: if gun_tag.is_empty() { "tag_weapon".to_owned() } else { gun_tag },
            attachments,
            via: via.to_owned(),
            hands: (!hands.is_empty()).then_some(hands),
        }
    }
}

/// The viewhands most anims on one skeleton preview on, and how many do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiblingHands {
    pub model: String,
    pub anims: usize,
}

/// A weapon as the index holds it: what it draws and the anims its fields name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeaponDef {
    pub name: String,
    /// The GDT's file name, lower-cased (`zm_weapons.gdt`).
    pub file: String,
    pub vm: WeaponViewmodel,
    /// (field, anim) for every field ending in `anim` with a value, in key order.
    pub refs: Vec<(String, String)>,
}

impl WeaponDef {
    /// A weapon from its effective values (any key case); `None` without a `gunModel` (nothing to draw).
    pub fn from_fields<'a>(name: &str, file: &str, fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<WeaponDef> {
        let mut map: HashMap<String, (String, String)> = HashMap::new();
        for (k, v) in fields {
            map.insert(k.to_ascii_lowercase(), (k.to_owned(), v.trim().to_owned()));
        }
        let value = |k: &str| map.get(&k.to_ascii_lowercase()).map(|(_, v)| v.clone()).unwrap_or_default();
        let gun = value("gunModel");
        if gun.is_empty() {
            return None;
        }
        let vm = WeaponViewmodel::from_values(name, &gun, &value, "");
        let mut refs: Vec<(String, String)> =
            map.values().filter(|(k, v)| k.to_ascii_lowercase().ends_with("anim") && !v.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect();
        refs.sort();
        Some(WeaponDef { name: name.to_owned(), file: file_key(file), vm, refs })
    }
}

/// An xanim as the index holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimDef {
    pub name: String,
    pub file: String,
    /// The skeleton key of its `model` (the file name, lower-cased); empty without one.
    pub skeleton: String,
    pub preview_model: String,
}

impl AnimDef {
    pub fn new(name: &str, file: &str, model: &str, preview_model: &str) -> AnimDef {
        AnimDef { name: name.to_owned(), file: file_key(file), skeleton: skeleton_key(model), preview_model: preview_model.trim().to_owned() }
    }
}

/// The editor's view over the disk index: what it holds with changes, and what it holds at all.
#[derive(Clone, Debug, Default)]
pub struct LiveDefs {
    /// Weapons and anims the editor holds with session edits (inherited values resolved), replacing disk.
    pub weapons: Vec<WeaponDef>,
    pub anims: Vec<AnimDef>,
    /// Folded names of every live weapon and xanim the editor holds, and the GDT file names it holds them in. A disk
    /// definition in one of those files whose name isn't held any more was deleted or renamed.
    pub held_names: HashSet<String>,
    pub held_files: HashSet<String>,
}

impl LiveDefs {
    fn replaces(&self, name: &str) -> bool {
        self.weapons.iter().any(|w| w.name.eq_ignore_ascii_case(name)) || self.anims.iter().any(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// Whether a disk definition still stands: not replaced by the editor's, and not gone from a file it holds.
    fn keeps(&self, name: &str, file: &str) -> bool {
        if self.replaces(name) {
            return false;
        }
        !self.held_files.contains(file) || self.held_names.contains(&name.to_ascii_lowercase())
    }
}

#[derive(Default)]
struct Index {
    weapons: Vec<WeaponDef>,
    anims: Vec<AnimDef>,
    /// By lower-cased anim name: (weapon index, field), in file order.
    by_anim: HashMap<String, Vec<(usize, String)>>,
    /// By skeleton key: anim indexes, in file order.
    anims_by_skeleton: HashMap<String, Vec<usize>>,
    weapon_by_name: HashMap<String, usize>,
    anim_by_name: HashMap<String, usize>,
}

impl Index {
    fn from_defs(weapons: Vec<WeaponDef>, anims: Vec<AnimDef>) -> Index {
        let mut index = Index { weapons, anims, ..Index::default() };
        for (i, w) in index.weapons.iter().enumerate() {
            index.weapon_by_name.entry(w.name.to_ascii_lowercase()).or_insert(i);
            for (field, anim) in &w.refs {
                index.by_anim.entry(anim.to_ascii_lowercase()).or_default().push((i, field.clone()));
            }
        }
        for (i, a) in index.anims.iter().enumerate() {
            index.anim_by_name.entry(a.name.to_ascii_lowercase()).or_insert(i);
            if !a.skeleton.is_empty() {
                index.anims_by_skeleton.entry(a.skeleton.clone()).or_default().push(i);
            }
        }
        index
    }
}

/// The session's lookup (one per install).
#[derive(Default)]
pub struct WeaponLookup {
    built: Mutex<Option<(PathBuf, Arc<Index>)>>,
}

/// The file-name key a GDT path is compared by.
pub fn file_key(path: &str) -> String {
    let v = path.trim().replace('\\', "/");
    v.rsplit('/').next().unwrap_or_default().to_lowercase()
}

fn skeleton_key(model: &str) -> String {
    file_key(model)
}

/// The weapons naming `anim` (lower-cased), merged with the editor's view: (def, fields naming it).
fn references<'a>(index: &'a Index, live: &'a LiveDefs, anim: &str) -> Vec<(&'a WeaponDef, Vec<String>)> {
    let mut out: Vec<(&WeaponDef, Vec<String>)> = Vec::new();
    let mut add = |w: &'a WeaponDef, field: &str| match out.iter_mut().find(|(d, _)| d.name.eq_ignore_ascii_case(&w.name)) {
        Some((_, fields)) => {
            if !fields.iter().any(|f| f == field) {
                fields.push(field.to_owned());
            }
        }
        None => out.push((w, vec![field.to_owned()])),
    };
    let key = anim.to_ascii_lowercase();
    for (i, field) in index.by_anim.get(&key).into_iter().flatten() {
        let w = &index.weapons[*i];
        if live.keeps(&w.name, &w.file) {
            add(w, field);
        }
    }
    for w in &live.weapons {
        for (field, a) in &w.refs {
            if a.eq_ignore_ascii_case(anim) {
                add(w, field);
            }
        }
    }
    out
}

/// The anims on `skeleton` (a key), merged with the editor's view.
fn on_skeleton<'a>(index: &'a Index, live: &'a LiveDefs, skeleton: &str) -> Vec<&'a AnimDef> {
    let mut out: Vec<&AnimDef> = index
        .anims_by_skeleton
        .get(skeleton)
        .into_iter()
        .flatten()
        .map(|i| &index.anims[*i])
        .filter(|a| live.keeps(&a.name, &a.file))
        .collect();
    out.extend(live.anims.iter().filter(|a| a.skeleton == skeleton));
    out
}

impl WeaponLookup {
    fn get(&self, source_data: &Path) -> Arc<Index> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((root, index)) = &*built
            && root == source_data
        {
            return index.clone();
        }
        let index = Arc::new(build(source_data));
        *built = Some((source_data.to_path_buf(), index.clone()));
        index
    }

    /// The weapon that plays `anim` (directly, or through a sibling on `skeleton_file`), from disk alone: the first in
    /// file order. [`WeaponLookup::candidates`] gives them all with the editor's view.
    pub fn find(&self, source_data: &Path, anim: &str, skeleton_file: Option<&str>) -> Option<WeaponViewmodel> {
        let index = self.get(source_data);
        let none = LiveDefs::default();
        if let Some((w, _)) = references(&index, &none, anim).into_iter().next() {
            return Some(WeaponViewmodel { via: format!("{} uses {anim}", w.name), ..w.vm.clone() });
        }
        let skeleton = skeleton_file.filter(|s| !s.trim().is_empty())?;
        on_skeleton(&index, &none, &skeleton_key(skeleton)).into_iter().find_map(|s| {
            references(&index, &none, &s.name).into_iter().next().map(|(w, _)| WeaponViewmodel { via: format!("{} uses {} (same skeleton)", w.name, s.name), ..w.vm.clone() })
        })
    }

    /// Every weapon that could play `anim`, merged with the editor's view: those naming it ([`AssocSource::Direct`]),
    /// then those naming another anim on `skeleton_file` ([`AssocSource::Sibling`]); each weapon once, at its
    /// strongest.
    pub fn candidates(&self, source_data: &Path, anim: &str, skeleton_file: Option<&str>, live: &LiveDefs) -> Vec<Candidate> {
        let index = self.get(source_data);
        candidates_in(&index, live, anim, skeleton_file)
    }

    /// One weapon by name, as the editor sees it (an explicit pick).
    pub fn weapon(&self, source_data: &Path, name: &str, live: &LiveDefs) -> Option<WeaponDef> {
        if let Some(w) = live.weapons.iter().find(|w| w.name.eq_ignore_ascii_case(name)) {
            return Some(w.clone());
        }
        let index = self.get(source_data);
        let w = &index.weapons[*index.weapon_by_name.get(&name.to_ascii_lowercase())?];
        live.keeps(&w.name, &w.file).then(|| w.clone())
    }

    /// The viewhands the anims on `skeleton_file` preview on most often; ties go to the name that sorts first.
    pub fn common_hands(&self, source_data: &Path, skeleton_file: Option<&str>) -> Option<SiblingHands> {
        self.hands_on(source_data, skeleton_file, &LiveDefs::default()).into_iter().next()
    }

    /// Every `previewModel` the anims on `skeleton_file` name, most used first (ties by name), with the editor's view.
    pub fn hands_on(&self, source_data: &Path, skeleton_file: Option<&str>, live: &LiveDefs) -> Vec<SiblingHands> {
        let Some(skeleton) = skeleton_file.filter(|s| !s.trim().is_empty()) else { return Vec::new() };
        let index = self.get(source_data);
        let mut counts: HashMap<String, SiblingHands> = HashMap::new();
        for a in on_skeleton(&index, live, &skeleton_key(skeleton)) {
            if !a.preview_model.is_empty() {
                counts.entry(a.preview_model.to_lowercase()).or_insert_with(|| SiblingHands { model: a.preview_model.clone(), anims: 0 }).anims += 1;
            }
        }
        let mut out: Vec<SiblingHands> = counts.into_values().collect();
        out.sort_by(|a, b| b.anims.cmp(&a.anims).then_with(|| a.model.to_lowercase().cmp(&b.model.to_lowercase())));
        out
    }
}

fn candidates_in(index: &Index, live: &LiveDefs, anim: &str, skeleton_file: Option<&str>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for (w, fields) in references(index, live, anim) {
        out.push(Candidate { vm: WeaponViewmodel { via: format!("{} uses {anim}", w.name), ..w.vm.clone() }, source: AssocSource::Direct, fields, clip: anim.to_owned() });
    }
    let Some(skeleton) = skeleton_file.filter(|s| !s.trim().is_empty()) else { return out };
    for sibling in on_skeleton(index, live, &skeleton_key(skeleton)) {
        if sibling.name.eq_ignore_ascii_case(anim) {
            continue;
        }
        for (w, fields) in references(index, live, &sibling.name) {
            if out.iter().any(|c| c.vm.weapon.eq_ignore_ascii_case(&w.name)) {
                continue;
            }
            out.push(Candidate {
                vm: WeaponViewmodel { via: format!("{} uses {} (same skeleton)", w.name, sibling.name), ..w.vm.clone() },
                source: AssocSource::Sibling,
                fields,
                clip: sibling.name.clone(),
            });
        }
    }
    out
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect(&path, out),
            Ok(_) if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdt")) => out.push(path),
            _ => {}
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// `name`'s fields with its parent chain merged (root first), and the root's gdf.
fn merged(raw: &HashMap<String, GdtEntry>, entry: &GdtEntry) -> (Option<String>, HashMap<String, String>) {
    let mut chain = vec![entry];
    let mut seen: HashSet<String> = HashSet::from([entry.name.to_ascii_lowercase()]);
    let mut next = entry.parent.clone();
    while let Some(p) = next.take() {
        let key = p.to_ascii_lowercase();
        if !seen.insert(key.clone()) {
            break;
        }
        if let Some(e) = raw.get(&key) {
            chain.push(e);
            next = e.parent.clone();
        }
    }
    let mut fields = HashMap::new();
    let mut gdf = None;
    for e in chain.iter().rev() {
        if gdf.is_none() {
            gdf.clone_from(&e.gdf);
        }
        for (k, v) in &e.fields {
            fields.insert(k.clone(), v.clone());
        }
    }
    (gdf, fields)
}

fn build(source_data: &Path) -> Index {
    let mut files = Vec::new();
    collect(source_data, &mut files);
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    let encoding = GdtEncoding::western();
    let mut entries: Vec<GdtEntry> = Vec::new();
    for file in files {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        if !contains(&bytes, b"weapon.gdf\"") && !contains(&bytes, b"\"xanim.gdf\"") {
            continue;
        }
        entries.extend(parse_gdt(&encoding.decode(&bytes), &file.to_string_lossy()));
    }
    let mut raw: HashMap<String, GdtEntry> = HashMap::new();
    for e in &entries {
        raw.entry(e.name.to_ascii_lowercase()).or_insert_with(|| e.clone());
    }
    let (mut weapons, mut anims) = (Vec::new(), Vec::new());
    for e in &entries {
        let (gdf, fields) = if e.parent.is_some() { merged(&raw, e) } else { (e.gdf.clone(), e.fields.clone()) };
        let Some(gdf) = gdf else { continue };
        let value = |k: &str| fields.iter().find(|(f, _)| f.eq_ignore_ascii_case(k)).map_or("", |(_, v)| v.trim());
        if gdf.eq_ignore_ascii_case("xanim.gdf") {
            let model = value("model");
            if !model.is_empty() {
                anims.push(AnimDef::new(&e.name, &e.source_file, model, value("previewModel")));
            }
        } else if gdf.to_lowercase().contains("weapon")
            && let Some(w) = WeaponDef::from_fields(&e.name, &e.source_file, fields.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        {
            weapons.push(w);
        }
    }
    Index::from_defs(weapons, anims)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GDT: &str = r#"{
	"wpn_test" ( "bulletweapon.gdf" )
	{
		"gunModel" "gun_view"
		"handModel" "hands_a"
		"idleAnim" "vm_idle"
		"attachViewModel1" "scope_a"
		"attachViewModelTag1" "tag_scope"
		"attachViewModel2" "scope_b"
		"attachViewModelTag2" "TAG_SCOPE"
	}
	"wpn_test_up" [ "wpn_test" ]
	{
		"reloadAnim" "vm_reload"
	}
	"vm_idle" ( "xanim.gdf" )
	{
		"model" "anims\\vm_skeleton.xmodel_bin"
		"previewModel" "hands_b"
	}
	"vm_inspect" ( "xanim.gdf" )
	{
		"model" "other\\VM_SKELETON.XMODEL_BIN"
		"previewModel" "hands_b"
	}
	"vm_other" ( "xanim.gdf" )
	{
		"model" "vm_skeleton.xmodel_bin"
		"previewModel" "hands_a"
	}
}"#;

    fn lookup() -> (tempfile::TempDir, WeaponLookup) {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("w.gdt"), GDT).expect("write");
        (dir, WeaponLookup::default())
    }

    #[test]
    fn ap_prev_23_weapons_are_found_by_anim_then_by_sibling_and_hands_by_vote() {
        let (dir, l) = lookup();
        let w = l.find(dir.path(), "VM_IDLE", None).expect("direct");
        assert_eq!((w.gun_model.as_str(), w.gun_tag.as_str(), w.hands.as_deref()), ("gun_view", "tag_weapon", Some("hands_a")));
        assert_eq!(w.via, "wpn_test uses VM_IDLE");
        assert_eq!(w.attachments, [ViewmodelAttachment { model: "scope_a".into(), tag: "tag_scope".into() }]);
        let s = l.find(dir.path(), "vm_inspect", Some("x\\vm_skeleton.xmodel_bin")).expect("sibling");
        assert_eq!(s.via, "wpn_test uses vm_idle (same skeleton)");
        assert!(l.find(dir.path(), "vm_inspect", None).is_none());
        let hands = l.common_hands(dir.path(), Some("vm_skeleton.xmodel_bin")).expect("hands");
        assert_eq!(hands, SiblingHands { model: "hands_b".into(), anims: 2 });
    }

    #[test]
    fn a_shared_clip_lists_every_weapon_and_derived_weapons_inherit_their_gun() {
        let (dir, l) = lookup();
        let c = l.candidates(dir.path(), "vm_idle", Some("vm_skeleton.xmodel_bin"), &LiveDefs::default());
        let names: Vec<(&str, AssocSource)> = c.iter().map(|c| (c.vm.weapon.as_str(), c.source)).collect();
        assert_eq!(names, [("wpn_test", AssocSource::Direct), ("wpn_test_up", AssocSource::Direct)], "the derived weapon inherits idleAnim");
        assert_eq!(c[1].vm.gun_model, "gun_view", "and the gun");
        let r = l.candidates(dir.path(), "vm_reload", None, &LiveDefs::default());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].fields, ["reloadAnim"]);
    }

    #[test]
    fn the_editors_view_replaces_disk_and_drops_what_it_no_longer_holds() {
        let (dir, l) = lookup();
        let held = |names: &[&str]| LiveDefs {
            held_names: names.iter().map(|n| n.to_ascii_lowercase()).collect(),
            held_files: HashSet::from(["w.gdt".to_owned()]),
            ..LiveDefs::default()
        };
        // An unsaved edit clears wpn_test's idleAnim: only the derived one (whose own values don't name it) is gone too
        // since it inherits from the edited parent, as the editor resolves it.
        let mut live = held(&["wpn_test", "wpn_test_up", "vm_idle"]);
        live.weapons.push(WeaponDef::from_fields("wpn_test", "w.gdt", [("gunModel", "gun_view")]).expect("def"));
        live.weapons.push(WeaponDef::from_fields("wpn_test_up", "w.gdt", [("gunModel", "gun_view"), ("reloadAnim", "vm_reload")]).expect("def"));
        assert!(l.candidates(dir.path(), "vm_idle", None, &live).is_empty(), "the removed reference is gone");
        // A new unsaved weapon naming it appears.
        live.weapons.push(WeaponDef::from_fields("wpn_new", "mine.gdt", [("gunModel", "gun_new"), ("fireAnim", "vm_idle")]).expect("def"));
        let c = l.candidates(dir.path(), "vm_idle", None, &live);
        assert_eq!(c.iter().map(|c| c.vm.weapon.as_str()).collect::<Vec<_>>(), ["wpn_new"]);
        // Deleted (or renamed) in the editor: the disk definition in a file the editor holds no longer counts.
        let gone = held(&["wpn_test_up", "vm_idle"]);
        let c = l.candidates(dir.path(), "vm_idle", None, &gone);
        assert_eq!(c.iter().map(|c| c.vm.weapon.as_str()).collect::<Vec<_>>(), ["wpn_test_up"]);
        assert!(l.weapon(dir.path(), "wpn_test", &gone).is_none());
        assert!(l.weapon(dir.path(), "WPN_TEST_UP", &gone).is_some());
        // An anim moved to another skeleton in the editor leaves its old siblings.
        let mut moved = held(&["wpn_test", "wpn_test_up", "vm_idle", "vm_inspect", "vm_other"]);
        moved.anims.push(AnimDef::new("vm_other", "w.gdt", "elsewhere.xmodel_bin", "hands_z"));
        let hands = l.hands_on(dir.path(), Some("vm_skeleton.xmodel_bin"), &moved);
        assert_eq!(hands, [SiblingHands { model: "hands_b".into(), anims: 2 }]);
    }

    #[test]
    fn a_weapon_without_a_gun_is_not_a_viewmodel() {
        assert!(WeaponDef::from_fields("w", "f.gdt", [("idleAnim", "vm_idle")]).is_none());
        let w = WeaponDef::from_fields("w", "C:\\x\\F.GDT", [("GunModel", " g "), ("idleAnim", "vm_idle"), ("emptyAnim", "")]).expect("def");
        assert_eq!((w.file.as_str(), w.vm.gun_model.as_str()), ("f.gdt", "g"));
        assert_eq!(w.refs, [("idleAnim".to_owned(), "vm_idle".to_owned())]);
    }
}
