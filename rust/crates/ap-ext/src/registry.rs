//! The installed extensions and what each asset type gets from them (C# `ExtensionRegistry`, AP-EXT-02 to 04). Loaded
//! once per window off the UI thread, alongside the deffiles; merged per type on first use and remembered. With nothing
//! installed every lookup is empty and the editor is exactly as without extensions.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ap_gdf::AssetSchema;
use ap_gdf::ci::{CiMap, eq_ignore_case};

use crate::loader::{self, Loaded};
use crate::manifest::{Diagnostic, Field, Manifest, Problem, RecordList, Section};

/// `APEX_EXTENSIONS_DIR`: points Apex at another extensions folder (tests, the harness).
pub const DIR_VARIABLE: &str = "APEX_EXTENSIONS_DIR";

/// Where extensions are installed: `APEX_EXTENSIONS_DIR` when set (passed in by the composition root), else
/// `%AppData%\Apex\extensions`.
pub fn directory(dir_variable: Option<&str>, app_data: &Path) -> PathBuf {
    directory_named(dir_variable, app_data, if cfg!(debug_assertions) { "Apex-dev" } else { "Apex" })
}

/// [`directory`] with the default folder named `app_folder`: `Apex` in a release build, `Apex-dev` in any other.
pub fn directory_named(dir_variable: Option<&str>, app_data: &Path, app_folder: &str) -> PathBuf {
    match dir_variable.filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => app_data.join(app_folder).join("extensions"),
    }
}

/// An extension's sections as one asset type gets them: fields its deffile already declares are left out.
#[derive(Debug, Clone)]
pub struct ExtensionSchema {
    pub manifest: Arc<Manifest>,
    pub sections: Vec<Section>,
}

impl ExtensionSchema {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn enabled_by(&self) -> Option<&str> {
        self.manifest.enabled_by.as_deref()
    }

    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.sections.iter().flat_map(|s| s.fields.iter())
    }

    pub fn records(&self) -> impl Iterator<Item = &RecordList> {
        self.sections.iter().flat_map(|s| s.records.iter())
    }

    /// The field whose key is `key` (any case).
    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields().find(|f| eq_ignore_case(&f.def.key, key))
    }

    /// The record list whose pattern is `key` (`wtKick#`).
    pub fn list(&self, key: &str) -> Option<&RecordList> {
        self.records().find(|l| eq_ignore_case(&l.def.key, key))
    }

    /// The record list one of whose numbered keys `key` is.
    pub fn list_of(&self, key: &str) -> Option<&RecordList> {
        self.records().find(|l| l.number_of(key).is_some())
    }
}

#[derive(Default)]
struct Merged {
    /// By type: the core schema it was merged against (live schemas replace mock ones) and the result.
    by_type: CiMap<(Arc<AssetSchema>, Arc<Vec<ExtensionSchema>>)>,
    diagnostics: Vec<Diagnostic>,
    reported: std::collections::HashSet<String>,
}

/// The loaded extensions. Any thread may read it; merging is behind a lock.
pub struct Registry {
    manifests: Vec<Arc<Manifest>>,
    merged: Mutex<Merged>,
}

impl Default for Registry {
    fn default() -> Self {
        Registry::new(Loaded::default())
    }
}

impl Registry {
    pub fn new(loaded: Loaded) -> Self {
        Registry {
            manifests: loaded.manifests.into_iter().map(Arc::new).collect(),
            merged: Mutex::new(Merged { diagnostics: loaded.diagnostics, ..Merged::default() }),
        }
    }

    /// Reads every manifest under `dir`. Any thread; never panics.
    pub fn load(dir: &Path) -> Self {
        Registry::new(loader::load_all(dir))
    }

    /// Re-merge enabled schemas so disabling a provider also releases its field names.
    pub fn enabled(self: &Arc<Self>, disabled: &std::collections::BTreeSet<String>) -> Arc<Self> {
        if disabled.is_empty() {
            return self.clone();
        }
        Arc::new(Self {
            manifests: self.manifests.iter().filter(|m| !disabled.contains(&m.id)).cloned().collect(),
            merged: Mutex::new(Merged { diagnostics: self.diagnostics(), ..Merged::default() }),
        })
    }

    pub fn manifests(&self) -> &[Arc<Manifest>] {
        &self.manifests
    }

    pub fn is_empty(&self) -> bool {
        self.manifests.is_empty()
    }

    pub fn manifest(&self, id: &str) -> Option<&Arc<Manifest>> {
        self.manifests.iter().find(|m| eq_ignore_case(&m.id, id))
    }

    /// What loading and merging had to say, in the order it was found.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.merged.lock().unwrap_or_else(PoisonError::into_inner).diagnostics.clone()
    }

    /// The extensions that add to `core`'s type, merged with it: a field whose key the deffile declares is left out
    /// (that key belongs in the GDT, which APE rewrites without extension keys), as is a field or list another extension
    /// already adds. An extension whose on/off key is a deffile key is left out of the type whole.
    pub fn for_type(&self, core: &Arc<AssetSchema>) -> Arc<Vec<ExtensionSchema>> {
        if self.manifests.is_empty() {
            return Arc::new(Vec::new());
        }
        let mut merged = self.merged.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((schema, result)) = merged.by_type.get(&core.type_name)
            && Arc::ptr_eq(schema, core)
        {
            return result.clone();
        }
        let result = Arc::new(self.merge(core, &mut merged));
        merged.by_type.insert(&core.type_name, (core.clone(), result.clone()));
        result
    }

    /// Merges every type an extension targets now, so what merging leaves out is known before an asset opens.
    pub fn check_targets<'s>(&self, schemas: impl IntoIterator<Item = &'s Arc<AssetSchema>>) {
        if self.manifests.is_empty() {
            return;
        }
        for s in schemas {
            self.for_type(s);
        }
    }

    fn merge(&self, core: &AssetSchema, merged: &mut Merged) -> Vec<ExtensionSchema> {
        let type_name = &core.type_name;
        let mut out = Vec::new();
        let mut taken = Taken::default();
        for m in &self.manifests {
            if !m.adds_to(type_name) {
                continue;
            }
            if let Some(flag) = &m.enabled_by
                && core.find(flag).is_some()
            {
                let message = format!(
                    "its enabledBy key {flag} is a {type_name} key (its deffile declares it), so the extension is left out of {type_name} assets."
                );
                report(merged, &m.id, Problem::Disabled, message);
                continue;
            }
            let mut sections = Vec::new();
            for s in &m.sections {
                let mut fields = Vec::with_capacity(s.fields.len());
                for f in &s.fields {
                    match taken.field_clash(core, &f.def.key, &m.id) {
                        Some(message) => report(merged, &m.id, Problem::Skipped, message),
                        None => fields.push(f.clone()),
                    }
                }
                let mut records = Vec::with_capacity(s.records.len());
                for r in &s.records {
                    match taken.list_clash(core, r, &m.id) {
                        Some(message) => report(merged, &m.id, Problem::Skipped, message),
                        None => records.push(r.clone()),
                    }
                }
                if !fields.is_empty() || !records.is_empty() {
                    sections.push(Section { fields, records, ..s.clone() });
                }
            }
            for s in &sections {
                for f in &s.fields {
                    taken.fields.insert(&f.def.key, m.id.clone());
                }
                for r in &s.records {
                    taken.lists.push((r.clone(), m.id.clone()));
                }
            }
            if !sections.is_empty() {
                out.push(ExtensionSchema { manifest: m.clone(), sections });
            }
        }
        out
    }
}

/// What earlier extensions (by id) already add to a type: their fields' keys and their lists, with their ids.
#[derive(Default)]
struct Taken {
    fields: CiMap<String>,
    lists: Vec<(RecordList, String)>,
}

impl Taken {
    /// Why a field can't join the type: its key is the deffile's, or another extension's field or numbered key.
    fn field_clash(&self, core: &AssetSchema, key: &str, id: &str) -> Option<String> {
        let type_name = &core.type_name;
        if core.find(key).is_some() {
            return Some(format!(
                "{key} is a {type_name} key (its deffile declares it), so its field is left out of {type_name} assets: that value belongs in the GDT."
            ));
        }
        let other = self
            .fields
            .get(key)
            .cloned()
            .or_else(|| self.lists.iter().find(|t| t.0.number_of(key).is_some()).map(|t| t.1.clone()))?;
        Some(format!("{key} is also a field of {other}, so {id}'s is left out of {type_name} assets."))
    }

    /// Why a list can't join the type: it would number a deffile key, another extension's field, or its list's keys.
    fn list_clash(&self, core: &AssetSchema, r: &RecordList, id: &str) -> Option<String> {
        let (type_name, pattern) = (&core.type_name, &r.def.key);
        // A deffile key the list would number (bulletweapon's own "foo1" for a "foo#") belongs to the GDT.
        if let Some(clash) = core.properties.iter().find(|p| r.number_of(&p.key).is_some()) {
            return Some(format!(
                "{pattern} would hold {}, a {type_name} key (its deffile declares it), so the list is left out of {type_name} assets.",
                clash.key
            ));
        }
        if let Some(field) = self.fields.keys().find(|k| r.number_of(k).is_some()) {
            let owner = self.fields.get(field).cloned().unwrap_or_default();
            return Some(format!(
                "{pattern} would hold {field}, a field of {owner}, so {id}'s list is left out of {type_name} assets."
            ));
        }
        let (list, owner) = self.lists.iter().find(|(t, _)| {
            eq_ignore_case(&t.base, &r.base) || r.number_of(&t.base).is_some() || t.number_of(&r.base).is_some()
        })?;
        Some(format!(
            "{pattern}'s keys are also {owner}'s {}, so {id}'s list is left out of {type_name} assets.",
            list.def.key
        ))
    }
}

fn report(merged: &mut Merged, id: &str, problem: Problem, message: String) {
    // A field left out of bulletweapon and of projectileweapon is two lines, but the same line is said once.
    if merged.reported.insert(format!("{id}|{message}")) {
        merged.diagnostics.push(Diagnostic { extension: id.to_owned(), problem, message });
    }
}

/// The line break between a notice's listed details (Windows', as the C#'s `Environment.NewLine`).
const NEWLINE: &str = "\r\n";

/// One calm notice after startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    /// The tooltip: the parser's or the OS's words, or the list of what was left out.
    pub detail: Option<String>,
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{} {noun}s", crate::text::thousands(n)) }
}

/// "its extension.json isn't valid JSON (line 12), so it was left out." → the sentence without the parenthesis, and
/// the parenthesis (a parser's or the OS's words) for the tooltip.
fn split_parser_detail(message: &str) -> (String, Option<String>) {
    let Some(open) = message.find(" (") else { return (message.to_owned(), None) };
    let Some(close) = message[open..].find(')').map(|c| c + open) else { return (message.to_owned(), None) };
    (format!("{}{}", &message[..open], &message[close + 1..]), Some(message[open + 2..close].to_owned()))
}

/// The startup notices for extensions (C# `MainViewModel.ReportExtensions`): one per extension with something left out
/// (notes aren't announced: they are in the section tooltip). One problem is said in the banner, the parser's detail in
/// its tooltip; several are counted, and listed (forty at most) in the tooltip.
pub fn startup_notices(diagnostics: &[Diagnostic]) -> Vec<Notice> {
    let mut by_extension: CiMap<Vec<&str>> = CiMap::new();
    for d in diagnostics.iter().filter(|d| d.problem != Problem::Note) {
        match by_extension.get_mut(&d.extension) {
            Some(list) => list.push(&d.message),
            None => by_extension.insert(&d.extension, vec![&d.message]),
        }
    }
    by_extension
        .iter()
        .map(|(id, problems)| {
            if let [one] = problems.as_slice() {
                let (said, parser) = split_parser_detail(one);
                return Notice { text: format!("The {id} extension: {said}"), detail: parser };
            }
            let lines: Vec<String> = problems.iter().map(|m| (*m).to_owned()).collect();
            Notice {
                text: format!(
                    "Apex left out {} of the {id} extension. Hover for what and why.",
                    plural(problems.len(), "part")
                ),
                detail: Some(crate::text::listed(&lines, 40, NEWLINE)),
            }
        })
        .collect()
}

/// The notice for extension blocks whose asset isn't in their GDT: `(gdt file name, asset, extension id)` each.
pub fn orphan_notice(orphans: &[(String, String, String)]) -> Option<Notice> {
    let (file, name, ext) = orphans.first()?;
    let text = if orphans.len() == 1 {
        format!(
            "{file}x has {ext} data for {name}, which isn't in {file} (renamed or deleted outside Apex?). Apex keeps it as it is."
        )
    } else {
        format!(
            "{} extension data blocks belong to assets that aren't in their GDTs (renamed or deleted outside Apex?). Apex keeps them as they are.",
            crate::text::thousands(orphans.len())
        )
    };
    let lines: Vec<String> = orphans.iter().map(|(f, n, e)| format!("{f}x: {n} ({e})")).collect();
    Some(Notice { text, detail: Some(crate::text::listed(&lines, 40, NEWLINE)) })
}

/// The notice for `.gdtx` files a removal left as its temp file, put back on load: `(gdt file name, sidecar path)`.
pub fn recovered_notice(recovered: &[(String, String)]) -> Option<Notice> {
    let (file, _) = recovered.first()?;
    let text = if recovered.len() == 1 {
        format!(
            "Apex put back {file}x: a save that was removing it didn't finish. Your unsaved changes are restored on top of it."
        )
    } else {
        format!(
            "Apex put back {} extension files that a save was removing when it didn't finish. Your unsaved changes are restored on top of them.",
            crate::text::thousands(recovered.len())
        )
    };
    let lines: Vec<String> = recovered.iter().map(|(_, p)| p.clone()).collect();
    Some(Notice { text, detail: Some(crate::text::listed(&lines, 40, NEWLINE)) })
}
