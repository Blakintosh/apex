//! The techsetdef library (C# `TechsetdefLibrary`): indexes `share\raw\techsetdefs_stable_toolsgfx`, loads a
//! techsetdef by the name a material's GDT `materialType` gives, and instantiates it per [`MaterialType`]
//! (materials.md §2). Thread-safe; instances and file lines are cached.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use ap_gdf::ci::{CiMap, cmp_ignore_case, fold, lower_char};
use ap_gdf::techset::TechsetdefTweak;

use super::preprocess::{self, Sources};
use super::syntax;
use super::techset::{Techset, build};
use super::types::MaterialType;
use super::unit::TechsetUnit;
use super::{TechsetError, file_name, file_stem};
use crate::shaders::full_path_of;

type Shared<T> = Arc<OnceLock<Result<Arc<T>, TechsetError>>>;
/// A file's lines and the write time they were read at.
type CachedLines = (Option<SystemTime>, Arc<Vec<String>>);
/// The every-type tweak layout, by field.
pub(crate) type TweakUnion = Arc<Vec<(String, TechsetdefTweak)>>;

/// The library over one techsetdef root.
pub struct TechsetdefLibrary {
    root: PathBuf,
    files: Vec<PathBuf>,
    by_name: CiMap<PathBuf>,
    lines: Mutex<HashMap<String, CachedLines>>,
    techsets: Mutex<HashMap<(String, MaterialType), Shared<Techset>>>,
    pub(crate) types: Mutex<Option<Arc<super::tweaks::TypeIndex>>>,
    pub(crate) tweaks: Mutex<HashMap<String, Arc<Vec<TechsetdefTweak>>>>,
    pub(crate) union: Mutex<Option<TweakUnion>>,
}

impl std::fmt::Debug for TechsetdefLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TechsetdefLibrary({})", self.root.display())
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn has_extension(path: &Path, ext: &str) -> bool {
    let name = path.to_string_lossy();
    name.len() >= ext.len() && name.is_char_boundary(name.len() - ext.len()) && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

impl TechsetdefLibrary {
    /// Indexes a techsetdef root (e.g. `<install>\share\raw\techsetdefs_stable_toolsgfx`): every `.techsetdef` and
    /// `.csdef` under it. A bare include name resolves to `include\` first, then the root, then any sub-folder.
    pub fn new(root: &Path) -> Result<Self, TechsetError> {
        let root = full_path_of(root);
        if !root.is_dir() {
            return Err(TechsetError::NotFound(format!("Techsetdef directory not found: {}", root.display())));
        }
        let mut files = Vec::new();
        walk(&root, &mut files).map_err(|e| TechsetError::io(&root, &e))?;
        files.retain(|f| has_extension(f, ".techsetdef") || has_extension(f, ".csdef"));
        files.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));

        let mut by_name = CiMap::new();
        let mut ranked: Vec<&PathBuf> = files.iter().collect();
        ranked.sort_by_key(|f| rank(&root, f));
        for f in ranked {
            by_name.try_add(&file_name(f), f.clone());
            by_name.try_add(&file_stem(f), f.clone());
        }
        Ok(TechsetdefLibrary {
            root,
            files,
            by_name,
            lines: Mutex::default(),
            techsets: Mutex::default(),
            types: Mutex::default(),
            tweaks: Mutex::default(),
            union: Mutex::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every `.techsetdef` and `.csdef` under the root, sorted ignoring case.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// True when a techsetdef of that name exists.
    pub fn contains(&self, material_type_name: &str) -> bool {
        self.find_file(material_type_name).is_some()
    }

    /// The techsetdef named `material_type_name` (with or without its extension), or `None`.
    pub fn find_file(&self, material_type_name: &str) -> Option<&PathBuf> {
        let name = material_type_name.trim();
        self.by_name.get(name).or_else(|| self.by_name.get(&format!("{name}.techsetdef")))
    }

    /// Loads the techsetdef a material's GDT `materialType` names (e.g. `lit`) for a material type. Built once per
    /// (name ignoring case, type); a failure is remembered too.
    pub fn load(&self, material_type_name: &str, material_type: MaterialType) -> Result<Arc<Techset>, TechsetError> {
        let name: String = material_type_name.trim().chars().map(lower_char).collect();
        let slot = {
            let mut map = self.techsets.lock().unwrap_or_else(PoisonError::into_inner);
            map.entry((name.clone(), material_type)).or_default().clone()
        };
        slot.get_or_init(|| self.build(&name, material_type).map(Arc::new)).clone()
    }

    fn build(&self, name: &str, material_type: MaterialType) -> Result<Techset, TechsetError> {
        let file = self
            .find_file(name)
            .ok_or_else(|| TechsetError::NotFound(format!("No techsetdef named '{name}' under {}.", self.root.display())))?
            .clone();
        let mut defines = HashMap::new();
        defines.insert("TOOLSGFX".to_owned(), "1".to_owned());
        for d in material_type.defines() {
            defines.insert(d.name, d.value);
        }
        let mut warnings = Vec::new();
        let mut order = Vec::new();
        let text = preprocess::run(&file, &mut defines, self, &mut order, &mut warnings).map_err(|e| TechsetError::io(&file, &e))?;
        let blocks = syntax::parse(&text, &file_name(&file), &mut warnings);
        let unit = TechsetUnit::new(blocks, warnings);
        Ok(build(file_stem(&file), material_type, file, order, unit))
    }

    /// The blocks one file declares itself, its includes left out, preprocessed with only `TOOLSGFX` defined.
    pub(crate) fn parse_own(&self, file: &Path) -> Result<Vec<syntax::TsBlock>, TechsetError> {
        let mut warnings = Vec::new();
        let text = preprocess::run(file, &mut ui_defines(), &NoIncludes(self), &mut Vec::new(), &mut warnings)
            .map_err(|e| TechsetError::io(file, &e))?;
        Ok(syntax::parse(&text, &file_name(file), &mut warnings))
    }

    /// A file's unit with its includes, preprocessed with only `TOOLSGFX` defined (what the material editor reads).
    pub(crate) fn parse_ui_unit(&self, file: &Path) -> Result<TechsetUnit, TechsetError> {
        let mut warnings = Vec::new();
        let text = preprocess::run(file, &mut ui_defines(), self, &mut Vec::new(), &mut warnings)
            .map_err(|e| TechsetError::io(file, &e))?;
        let blocks = syntax::parse(&text, &file_name(file), &mut warnings);
        Ok(TechsetUnit::new(blocks, warnings))
    }

    /// True for a file under `include\` or directly in the root: those are includes, not material types.
    pub(crate) fn is_include_file(&self, file: &Path) -> bool {
        let rel = relative_slash(&self.root, file);
        starts_with_ignore_case(&rel, "include/") || !rel.contains('/')
    }

    fn lines_of(&self, path: &Path) -> std::io::Result<Arc<Vec<String>>> {
        let key = fold(&path.to_string_lossy());
        let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Some((s, lines)) = self.lines.lock().unwrap_or_else(PoisonError::into_inner).get(&key)
            && *s == stamp
            && stamp.is_some()
        {
            return Ok(lines.clone());
        }
        let lines = Arc::new(read_all_lines(&std::fs::read(path)?));
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (stamp, lines.clone()));
        Ok(lines)
    }
}

/// `#include` resolution: next to the including file (as written, then with `.techsetdef`), then by name.
impl Sources for TechsetdefLibrary {
    fn resolve_include(&self, name: &str, from: &Path) -> Option<PathBuf> {
        let dir = from.parent().unwrap_or(Path::new(""));
        let local = dir.join(name);
        if local.is_file() {
            return Some(full_path_of(&local));
        }
        let with_ext = PathBuf::from(format!("{}.techsetdef", local.to_string_lossy()));
        if with_ext.is_file() {
            return Some(full_path_of(&with_ext));
        }
        self.by_name.get(name).or_else(|| self.by_name.get(&file_name(Path::new(name)))).cloned()
    }

    fn read_lines(&self, path: &Path) -> std::io::Result<Arc<Vec<String>>> {
        self.lines_of(path)
    }
}

/// Reads like the library but resolves no include.
struct NoIncludes<'a>(&'a TechsetdefLibrary);

impl Sources for NoIncludes<'_> {
    fn resolve_include(&self, _: &str, _: &Path) -> Option<PathBuf> {
        None
    }

    fn read_lines(&self, path: &Path) -> std::io::Result<Arc<Vec<String>>> {
        self.0.lines_of(path)
    }
}

fn ui_defines() -> HashMap<String, String> {
    HashMap::from([("TOOLSGFX".to_owned(), "1".to_owned())])
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// `Path.GetRelativePath(root, file)` with `/` separators.
pub(crate) fn relative_slash(root: &Path, file: &Path) -> String {
    crate::shaders::relative_path(root, file).replace('\\', "/")
}

fn rank(root: &Path, f: &Path) -> u8 {
    let rel = relative_slash(root, f);
    if starts_with_ignore_case(&rel, "include/") {
        0
    } else if rel.contains('/') {
        2
    } else {
        1
    }
}

/// `File.ReadAllLines`: the encoding from a byte-order mark (UTF-8 otherwise), lines split at CR LF, LF or CR, and no
/// empty last line for a trailing break.
pub(crate) fn read_all_lines(bytes: &[u8]) -> Vec<String> {
    let text = decode_text(bytes);
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                lines.push(std::mem::take(&mut cur));
            }
            '\n' => lines.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8], le: bool| {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(|c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, false)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}
