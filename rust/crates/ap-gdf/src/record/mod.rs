//! The recording `asset` host passed to `GenerateUI` (C# `RecordingAsset`). Each `AddEntry_*` registers an entry
//! (the first registration of a key wins; later ones are dead throwaways), chained modifiers set its title, range,
//! visibility and value, and queries answer from the entries' current values. A host seeded from a real asset
//! answers with the asset's saved values instead of the factory defaults, so conditional `Show`/`Enable` and
//! control flow evaluate as APE would for that asset.

mod control;
mod entry;
mod techsets;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub use self::control::{EntryControl, EntryVariable};
pub use self::entry::{ComponentPlace, EntryKind, RecordedButton, RecordedEntry, Recording};

use crate::ci::CiMap;
use crate::techset::TechsetdefLibrary;
use crate::value::{Host, HostError, Scalar, Value};

/// The `asset` a `GenerateUI` run records into.
pub struct RecordingAsset {
    name: String,
    seed: Option<Arc<CiMap<String>>>,
    techsets: Option<Arc<dyn TechsetdefLibrary>>,
    legacy_unadded_reads: bool,
    pub(crate) state: RefCell<Recording>,
}

fn arg_str(a: &[Value], i: usize) -> Option<Arc<str>> {
    a.get(i).map(Value::as_str)
}

impl RecordingAsset {
    /// The default-state host: entry values are the script's factory defaults, `GetName` answers "default", and
    /// the techsetdef calls answer for every material type at once (the type's static schema).
    pub fn new(techsets: Option<Arc<dyn TechsetdefLibrary>>) -> Self {
        RecordingAsset {
            name: "default".to_owned(),
            seed: None,
            techsets,
            legacy_unadded_reads: false,
            state: RefCell::default(),
        }
    }

    /// A host seeded from a real asset: entries whose key has a saved (own or inherited) value answer with it, and
    /// `GetName` returns the asset's name.
    pub fn seeded(name: &str, seed: Arc<CiMap<String>>, techsets: Option<Arc<dyn TechsetdefLibrary>>) -> Self {
        RecordingAsset {
            name: name.to_owned(),
            seed: Some(seed),
            techsets,
            legacy_unadded_reads: false,
            state: RefCell::default(),
        }
    }

    /// Diagnostics only: a key read before its entry is added answers "" (the behaviour before such reads got the
    /// saved value).
    pub fn with_legacy_unadded_reads(mut self, on: bool) -> Self {
        self.legacy_unadded_reads = on;
        self
    }

    /// The default-state run builds the static schema.
    fn schema_run(&self) -> bool {
        self.seed.is_none()
    }

    /// Takes what the run recorded, leaving the host empty.
    pub fn take_recording(&self) -> Recording {
        std::mem::take(&mut *self.state.borrow_mut())
    }

    fn control(self: &Rc<Self>, entry: Option<usize>) -> Value {
        Value::Host(Rc::new(EntryControl::new(self.clone(), entry)))
    }

    /// Registers an entry, returning its arena index. The first registration of a key wins; a later one is kept
    /// only as a dead throwaway its control writes into.
    fn register_index(&self, mut e: RecordedEntry) -> usize {
        let mut st = self.state.borrow_mut();
        let i = st.arena.len();
        if st.by_name.contains(e.primary_name()) {
            e.dead = true;
            st.arena.push(e);
            return i;
        }
        let seeded = self.seed.as_ref().and_then(|s| s.get(e.primary_name()).cloned());
        e.order = st.next_order();
        st.arena.push(e);
        let path = st.category_path.clone();
        st.file(i, &path);
        st.registered.push(i);
        let names = st.arena[i].names.clone();
        for n in &names {
            st.by_name.try_add(n, i);
        }
        // A saved value (own or inherited) overrides the factory default, exactly as APE loads it.
        if let Some(saved) = seeded {
            st.arena[i].value = Scalar::str(&saved);
            st.arena[i].seeded = true;
        }
        i
    }

    fn register(self: &Rc<Self>, e: RecordedEntry) -> Value {
        let i = self.register_index(e);
        self.control(Some(i))
    }

    fn named(kind: EntryKind, a: &[Value]) -> RecordedEntry {
        let mut e = RecordedEntry::new(kind);
        e.names.push(arg_str(a, 0).map_or_else(String::new, |s| s.to_string()));
        e
    }

    /// The text-like factories: the default is argument `default_index` (none for `None`), held as text.
    fn simple_index(&self, kind: EntryKind, a: &[Value], default_index: Option<usize>) -> usize {
        let mut e = Self::named(kind, a);
        let def = default_index.and_then(|i| a.get(i)).map_or_else(|| Scalar::str(""), Scalar::from);
        e.value = if def.is_null() { Scalar::str("") } else { Scalar::Str(def.as_str()) };
        e.defaults.push(def);
        self.register_index(e)
    }

    fn simple(self: &Rc<Self>, kind: EntryKind, a: &[Value], default_index: Option<usize>) -> Value {
        let i = self.simple_index(kind, a, default_index);
        self.control(Some(i))
    }

    /// `simple` with no default, then `fill` on the entry unless it was a dead duplicate.
    fn simple_then(self: &Rc<Self>, kind: EntryKind, a: &[Value], fill: impl FnOnce(&mut RecordedEntry)) -> Value {
        let i = self.simple_index(kind, a, None);
        let mut st = self.state.borrow_mut();
        if !st.arena[i].dead {
            fill(&mut st.arena[i]);
        }
        drop(st);
        self.control(Some(i))
    }

    fn numeric(self: &Rc<Self>, kind: EntryKind, a: &[Value]) -> Value {
        let mut e = Self::named(kind, a);
        let def = a.get(1).map_or(Scalar::Int(0), Scalar::from);
        e.defaults.push(def.clone());
        e.value = def;
        if a.len() >= 4 {
            e.min = a[2].as_double();
            e.max = a[3].as_double();
            e.has_range = e.max > e.min;
        }
        self.register(e)
    }

    fn vector(self: &Rc<Self>, kind: EntryKind, n: usize, a: &[Value]) -> Value {
        let mut e = RecordedEntry::new(kind);
        e.names.extend(a.iter().take(n).map(|v| v.as_str().to_string()));
        for i in 0..n {
            e.defaults.push(a.get(n + i).map_or(Scalar::Int(0), Scalar::from));
        }
        if a.len() > 2 * n + 1 {
            e.min = a[2 * n].as_double();
            e.max = a[2 * n + 1].as_double();
            e.has_range = e.max > e.min;
        }
        self.register(e)
    }

    /// `Lookup`: the entry a query names, recording the name in the read-set.
    fn lookup(&self, a: &[Value]) -> Option<usize> {
        let name = arg_str(a, 0)?;
        let mut st = self.state.borrow_mut();
        st.queried_names.add(&name);
        st.by_name.get(&name).copied()
    }

    /// A key read before its entry was added: the asset's saved value (a seeded run), recording the read.
    fn unregistered(&self, a: &[Value]) -> Option<String> {
        let seed = self.seed.as_ref()?;
        if self.legacy_unadded_reads {
            return None;
        }
        let name = arg_str(a, 0)?;
        self.state.borrow_mut().unregistered_reads.add(&name);
        seed.get(&name).cloned()
    }

    /// An entry's value as the script reads it; records that it was read.
    pub(crate) fn read(&self, i: usize) -> Scalar {
        let mut st = self.state.borrow_mut();
        st.arena[i].value_read = true;
        st.arena[i].value.clone()
    }

    fn library(&self) -> Option<&dyn TechsetdefLibrary> {
        self.techsets.as_deref()
    }
}

impl RecordingAsset {
    /// The `AddEntry_*` factories; `None` for any other method.
    fn factory(self: &Rc<Self>, method: &str, a: &[Value]) -> Option<Value> {
        Some(match method {
            "AddEntry_String" => self.simple(EntryKind::String, a, Some(1)),
            "AddEntry_Text" => self.simple(EntryKind::Text, a, Some(1)),
            "AddEntry_Path" => self.simple(EntryKind::Path, a, Some(1)),
            "AddEntry_XModel" => self.simple(EntryKind::XModel, a, Some(1)),
            "AddEntry_Texture" => self.simple(EntryKind::Texture, a, Some(1)),
            "AddEntry_Label" => self.simple(EntryKind::Label, a, Some(1)),
            "AddEntry_LensFlare" => self.simple(EntryKind::LensFlare, a, None),
            "AddEntry_BoneCombo" => {
                let keys = arg_str(a, 1);
                self.simple_then(EntryKind::BoneCombo, a, |e| {
                    if let Some(k) = keys {
                        e.model_keys = k.to_string();
                    }
                })
            }
            "AddEntry_FileCombo" => {
                let (path, filter) = (arg_str(a, 1), arg_str(a, 2));
                self.simple_then(EntryKind::FileCombo, a, |e| {
                    if let Some(p) = path {
                        e.relative_path = p.to_string();
                    }
                    if let Some(f) = filter {
                        e.file_filter = f.to_string();
                    }
                })
            }
            // Adding a group again adds to it (ainames adds "rankButtons" once per button).
            "AddEntry_ButtonGroup" => {
                let existing = arg_str(a, 0).and_then(|n| {
                    let st = self.state.borrow();
                    st.by_name.get(&n).copied().filter(|&i| st.arena[i].kind == EntryKind::ButtonGroup)
                });
                match existing {
                    Some(i) => self.control(Some(i)),
                    None => self.simple(EntryKind::ButtonGroup, a, None),
                }
            }
            "AddEntry_Float" => self.numeric(EntryKind::Float, a),
            "AddEntry_Int" => self.numeric(EntryKind::Int, a),
            "AddEntry_CheckBox" => {
                let mut e = Self::named(EntryKind::CheckBox, a);
                let def = a.get(1).is_some_and(Value::as_bool);
                e.defaults.push(Scalar::Bool(def));
                e.value = Scalar::Bool(def);
                self.register(e)
            }
            "AddEntry_Combo" => {
                let mut e = Self::named(EntryKind::Combo, a);
                let options = arg_str(a, 1);
                let per_asset = options.as_ref().is_some_and(|o| {
                    !o.is_empty() && self.state.borrow().per_asset_options.iter().any(|p| Arc::ptr_eq(p, o))
                });
                e.combo_options = options.map_or_else(String::new, |o| o.to_string());
                e.options_per_asset = per_asset;
                e.defaults.push(Scalar::str(""));
                e.value = Scalar::str("");
                self.register(e)
            }
            "AddEntry_AssetCombo" => {
                let mut e = Self::named(EntryKind::AssetCombo, a);
                e.asset_type = arg_str(a, 1).map_or_else(String::new, |s| s.to_string());
                e.defaults.push(Scalar::str(""));
                e.value = Scalar::str("");
                self.register(e)
            }
            "AddEntry_Color" => {
                let mut e = Self::named(EntryKind::Color, a);
                let part = |i: usize, d: &str| arg_str(a, i).map_or_else(|| d.to_owned(), |s| s.to_string());
                let def = format!("{} {} {} {}", part(1, "0"), part(2, "0"), part(3, "0"), part(4, "1"));
                e.defaults.push(Scalar::str(&def));
                e.value = Scalar::str(&def);
                self.register(e)
            }
            "AddEntry_Vector2" => self.vector(EntryKind::Vector2, 2, a),
            "AddEntry_Vector3" => self.vector(EntryKind::Vector3, 3, a),
            "AddEntry_Vector4" => self.vector(EntryKind::Vector4, 4, a),
            _ => return None,
        })
    }
}

impl Host for RecordingAsset {
    fn invoke(self: Rc<Self>, method: &str, a: &[Value]) -> Result<Value, HostError> {
        if let Some(control) = self.factory(method, a) {
            return Ok(control);
        }
        let lib_err = |e: String| HostError(e);
        Ok(match method {
            "BeginCategory" => {
                self.state.borrow_mut().category_path = arg_str(a, 0).map_or_else(String::new, |s| s.to_string());
                Value::Null
            }
            "SetGraphColor" | "ScrollToEntry" | "AddCompositeImageEntries" => Value::Null,
            "AddTechsetdefMaterialEntries" => {
                let ty = arg_str(a, 1).map_or_else(String::new, |s| s.to_string());
                self.add_techsetdef_material_entries(&ty)?;
                Value::Null
            }
            // Shows a (typically hidden) entry and re-files it under the current category: weapon "mods" is added
            // hidden, then ShowEntry'd inside BeginCategory("Weapon Perks").
            "ShowEntry" => {
                if let Some(name) = arg_str(a, 0) {
                    let mut st = self.state.borrow_mut();
                    if let Some(&i) = st.by_name.get(&name) {
                        st.arena[i].visible = true;
                        st.arena[i].placed = true;
                        let path = st.category_path.clone();
                        st.file(i, &path);
                    }
                }
                Value::Null
            }
            "GetEntryControl" => {
                let i = self.lookup(a);
                self.control(i)
            }
            "GetEntryVariable" => {
                let i = self.lookup(a);
                Value::Host(Rc::new(EntryVariable::new(self.clone(), i)))
            }
            // An entry not added yet still has the asset's saved value (scriptbundle and vehicleriders read an
            // object's name before adding its entries, to title its section).
            "GetEntryValue" => match self.lookup(a) {
                None => Value::from(self.unregistered(a).unwrap_or_default()),
                Some(i) => Value::Str(self.read(i).as_str()),
            },
            "GetEntryBool" => Value::Bool(match self.lookup(a) {
                None => self.unregistered(a).is_some_and(|s| Value::from(s).as_bool()),
                Some(i) => self.read(i).as_bool(),
            }),
            "GetEntryInt" => Value::Int(match self.lookup(a) {
                None => self.unregistered(a).map_or(0, |s| Value::from(s).as_long()),
                Some(i) => self.read(i).as_long(),
            }),
            "GetEntryFloat" => Value::Float(match self.lookup(a) {
                None => self.unregistered(a).map_or(0.0, |s| Value::from(s).as_double()),
                Some(i) => self.read(i).as_double(),
            }),
            "GetName" => {
                self.state.borrow_mut().name_read = true;
                Value::from(self.name.as_str())
            }
            "IsTechsetdefMaterial" => Value::Bool(match self.library() {
                None => false,
                Some(_) if self.schema_run() => true,
                Some(lib) => lib.is_material_type(&arg_str(a, 0).unwrap_or_else(|| "".into())).map_err(lib_err)?,
            }),
            "GetTechsetdefCategories" => match self.library() {
                Some(lib) => Value::from(lib.material_categories().map_err(lib_err)?.join(" | ")),
                None => Value::from(""),
            },
            "GetTechsetdefTypes" => {
                let list: Arc<str> = match (self.library(), arg_str(a, 0)) {
                    (Some(lib), Some(category)) => {
                        lib.material_types_in(&category).map_err(lib_err)?.join(" | ").into()
                    }
                    _ => "".into(),
                };
                self.state.borrow_mut().per_asset_options.push(list.clone());
                Value::Str(list)
            }
            "GetMaterialCompositeImages" => Value::Array(Rc::default()),
            _ => Value::Null,
        })
    }

    fn type_name(&self) -> &'static str {
        "Apex.Editor.Services.Gdf.RecordingAsset"
    }
}

#[cfg(test)]
mod tests;
