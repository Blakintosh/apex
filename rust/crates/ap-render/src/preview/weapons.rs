//! The weapon that plays an xanim as a viewmodel anim (C# `WeaponViewmodelLookup`, AP-PREV-23): its view gun, the tag
//! it hangs from, its attached view models and its viewhands. Weapons name their viewmodel anims (`idleAnim`,
//! `reloadAnim`, …); an anim no weapon names is matched through its siblings, the anims exported against the same
//! skeleton file. Built once per session from the GDTs under `source_data` (only files holding weapon or xanim entries
//! are parsed), so edits made since are not seen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ap_gdt::encoding::GdtEncoding;
use ap_render_data::assets::gdt::parse_gdt;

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

#[derive(Default)]
struct Index {
    /// By lower-cased anim name: the first weapon naming it.
    by_anim: HashMap<String, WeaponViewmodel>,
    /// By skeleton key: its anims, in file order.
    anims_by_skeleton: HashMap<String, Vec<String>>,
    /// By skeleton key: each previewModel (lower-cased key → (as written, count)).
    preview_models: HashMap<String, HashMap<String, (String, usize)>>,
}

/// The session's lookup (one per install).
#[derive(Default)]
pub struct WeaponLookup {
    built: Mutex<Option<(PathBuf, Arc<Index>)>>,
}

fn skeleton_key(model: &str) -> String {
    let v = model.trim().replace('\\', "/");
    v.rsplit('/').next().unwrap_or_default().to_lowercase()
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

    /// The weapon that plays `anim` (directly, or through a sibling on `skeleton_file`).
    pub fn find(&self, source_data: &Path, anim: &str, skeleton_file: Option<&str>) -> Option<WeaponViewmodel> {
        let index = self.get(source_data);
        if let Some(w) = index.by_anim.get(&anim.to_lowercase()) {
            return Some(WeaponViewmodel { via: format!("{} uses {anim}", w.weapon), ..w.clone() });
        }
        let skeleton = skeleton_file.filter(|s| !s.trim().is_empty())?;
        let siblings = index.anims_by_skeleton.get(&skeleton_key(skeleton))?;
        siblings.iter().find_map(|s| {
            index.by_anim.get(&s.to_lowercase()).map(|w| WeaponViewmodel { via: format!("{} uses {s} (same skeleton)", w.weapon), ..w.clone() })
        })
    }

    /// The viewhands the anims on `skeleton_file` preview on most often; ties go to the name that sorts first.
    pub fn common_hands(&self, source_data: &Path, skeleton_file: Option<&str>) -> Option<SiblingHands> {
        let skeleton = skeleton_file.filter(|s| !s.trim().is_empty())?;
        let index = self.get(source_data);
        let counts = index.preview_models.get(&skeleton_key(skeleton))?;
        counts
            .values()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.to_lowercase().cmp(&a.0.to_lowercase())))
            .map(|(model, anims)| SiblingHands { model: model.clone(), anims: *anims })
    }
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

fn build(source_data: &Path) -> Index {
    let mut index = Index::default();
    let mut files = Vec::new();
    collect(source_data, &mut files);
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    let encoding = GdtEncoding::western();
    for file in files {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let (weapons, anims) = (contains(&bytes, b"weapon.gdf\""), contains(&bytes, b"\"xanim.gdf\""));
        if !weapons && !anims {
            continue;
        }
        for e in parse_gdt(&encoding.decode(&bytes), &file.to_string_lossy()) {
            let Some(gdf) = &e.gdf else { continue };
            let field = |k: &str| e.fields.get(k).map_or("", |v| v.trim());
            if gdf.eq_ignore_ascii_case("xanim.gdf") {
                let model = field("model");
                if model.is_empty() {
                    continue;
                }
                let key = skeleton_key(model);
                index.anims_by_skeleton.entry(key.clone()).or_default().push(e.name.clone());
                let preview = field("previewModel");
                if !preview.is_empty() {
                    let counts = index.preview_models.entry(key).or_default();
                    counts.entry(preview.to_lowercase()).or_insert_with(|| (preview.to_owned(), 0)).1 += 1;
                }
            } else if gdf.to_lowercase().contains("weapon") && !field("gunModel").is_empty() {
                let value = |k: &str| e.fields.get(k).cloned().unwrap_or_default();
                let vm = WeaponViewmodel::from_values(&e.name, field("gunModel"), &value, "");
                let mut keys: Vec<(&String, &String)> = e.fields.iter().collect();
                keys.sort();
                for (k, v) in keys {
                    if k.to_lowercase().ends_with("anim") && !v.trim().is_empty() {
                        index.by_anim.entry(v.trim().to_lowercase()).or_insert_with(|| vm.clone());
                    }
                }
            }
        }
    }
    index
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

    #[test]
    fn ap_prev_23_weapons_are_found_by_anim_then_by_sibling_and_hands_by_vote() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("w.gdt"), GDT).expect("write");
        let l = WeaponLookup::default();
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
}
