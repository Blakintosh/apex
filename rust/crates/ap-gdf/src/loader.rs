//! Loads every asset-type deffile into an editing schema (C# `GdfSchemaLoader`): each `*.awi` is lexed, parsed with
//! its `#include`s and its `GenerateUI` run against a recording host. The files come through [`Source`], so this
//! crate never touches the disk; a shared header is read and parsed once per load and merged into every includer.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast::Program;
use crate::ci::{CiMap, cmp_ignore_case, fold};
use crate::interp;
use crate::mapper;
use crate::parse::parse_source;
use crate::record::RecordingAsset;
use crate::schema::AssetSchema;
use crate::techset::TechsetdefLibrary;
use crate::text::decode_text;

/// The deffiles folder, as the loader sees it.
pub trait Source {
    /// The bytes of the file at `relative` (to the deffiles folder; `/`-separated, `..` allowed), or `None` when it
    /// doesn't exist or can't be read.
    fn read(&self, relative: &str) -> Option<Vec<u8>>;
    /// The names of the files directly in the deffiles folder.
    fn files(&self) -> Vec<String>;
}

/// One loaded type: its program (for per-asset runs), the keys its schema run placed, and how many entries the run
/// registered.
#[derive(Clone, Debug)]
pub struct LoadedType {
    pub program: Arc<Program>,
    pub schema_placed: Vec<String>,
    pub entries: usize,
}

/// Every type that loaded, by file stem (case-insensitive).
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub schemas: CiMap<Arc<AssetSchema>>,
    pub types: CiMap<LoadedType>,
}

impl Loaded {
    /// Registers every type's program with `runtime`.
    pub fn register_all(&self, runtime: &crate::runtime::GdfRuntime) {
        for (name, t) in self.types.iter() {
            runtime.register(name, t.program.clone(), &t.schema_placed);
        }
    }
}

/// One file's includes and top-level declarations. A parse error keeps the declarations before it.
struct ParsedFile {
    includes: Vec<String>,
    decls: Program,
    error: Option<String>,
}

impl ParsedFile {
    fn parse(bytes: &[u8]) -> ParsedFile {
        let src = decode_text(bytes);
        let includes = include_names(&src);
        let mut decls = Program::default();
        let error = parse_source(&src, &mut decls).err().map(|e| e.to_string());
        ParsedFile { includes, decls, error }
    }
}

/// The names of `#include "name"` (regex `#include\s+"([^"]+)"`), wherever they appear: commented-out ones too.
pub fn include_names(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(at) = rest.find("#include") {
        let after = &rest[at + "#include".len()..];
        let trimmed = after.trim_start();
        let ws = after.len() - trimmed.len();
        if ws > 0
            && let Some(body) = trimmed.strip_prefix('"')
            && let Some(close) = body.find('"')
            && close > 0
        {
            out.push(body[..close].to_owned());
            rest = &body[close + 1..];
            continue;
        }
        rest = &rest[at + 1..];
    }
    out
}

/// `Path.GetFullPath(Path.Combine(deffiles, name))` relative to the deffiles folder: separators made `/`, `.` and
/// `..` resolved (a `..` past the folder is kept). An absolute name stays absolute.
pub fn normalize(name: &str) -> String {
    let unified = name.replace('\\', "/");
    let absolute = unified.starts_with('/') || unified.as_bytes().get(1) == Some(&b':');
    let mut parts: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        match seg {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") && !(absolute && parts.len() == 1) => {
                parts.pop();
            }
            _ => parts.push(seg),
        }
    }
    let joined = parts.join("/");
    if unified.starts_with('/') { format!("/{joined}") } else { joined }
}

struct Loader<'a> {
    source: &'a dyn Source,
    files: HashMap<String, Option<Rc<ParsedFile>>>,
}

impl Loader<'_> {
    fn parsed(&mut self, path: &str) -> Option<Rc<ParsedFile>> {
        let key = fold(path);
        if let Some(f) = self.files.get(&key) {
            return f.clone();
        }
        let file = self.source.read(path).map(|bytes| Rc::new(ParsedFile::parse(&bytes)));
        self.files.insert(key, file.clone());
        file
    }

    fn build_program(&mut self, main: &str, warn: &mut dyn FnMut(&str)) -> Program {
        let mut prog = Program::default();
        let mut seen = std::collections::HashSet::new();
        self.load_file(main, &mut prog, &mut seen, warn);
        prog
    }

    fn load_file(
        &mut self,
        name: &str,
        prog: &mut Program,
        seen: &mut std::collections::HashSet<String>,
        warn: &mut dyn FnMut(&str),
    ) {
        let path = normalize(name);
        if !seen.insert(fold(&path)) {
            return;
        }
        let Some(file) = self.parsed(&path) else { return };
        // Includes first, so their declarations come before the includer's.
        for inc in &file.includes {
            self.load_file(inc, prog, seen, warn);
        }
        prog.merge(&file.decls);
        if let Some(error) = &file.error {
            let file_name = path.rsplit('/').next().unwrap_or(&path);
            warn(&format!("parse error in {file_name}: {error}"));
        }
    }
}

/// True for the asset-type deffiles: `*.awi`, except `*_old` and `*_bkp` backups.
fn is_type_file(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    let (stem, ext) = (&name[..dot], &name[dot..]);
    if !ext.eq_ignore_ascii_case(".awi") {
        return None;
    }
    let lower = stem.to_ascii_lowercase();
    if lower.ends_with("_old") || lower.ends_with("_bkp") {
        return None;
    }
    Some(stem)
}

/// Loads every asset-type deffile in `source`. Problems go to `warn` (a type without `GenerateUI`, a parse error,
/// a runtime error); a type whose run fails keeps whatever it recorded before the failure.
pub fn load_all(
    source: &dyn Source,
    techsets: Option<Arc<dyn TechsetdefLibrary>>,
    warn: &mut dyn FnMut(&str),
) -> Loaded {
    let mut names: Vec<String> = source.files().into_iter().filter(|n| is_type_file(n).is_some()).collect();
    names.sort_by(|a, b| cmp_ignore_case(a, b));
    let mut loader = Loader { source, files: HashMap::new() };
    let mut loaded = Loaded::default();
    for name in &names {
        let Some(stem) = is_type_file(name) else { continue };
        let prog = loader.build_program(name, warn);
        if prog.func("GenerateUI").is_none() {
            warn(&format!("{stem}: no GenerateUI"));
            continue;
        }
        let host = Rc::new(RecordingAsset::new(techsets.clone()));
        interp::run(&prog, "GenerateUI", host.clone(), &mut |msg| warn(&format!("{stem}: {msg}")));
        let rec = host.take_recording();
        let schema = mapper::build(stem, &rec);
        let schema_placed =
            rec.entries().filter(|e| e.placed && !e.dead).flat_map(|e| e.names.iter().cloned()).collect();
        let entries = rec.entries().count();
        loaded.schemas.insert(stem, Arc::new(schema));
        loaded.types.insert(stem, LoadedType { program: Arc::new(prog), schema_placed, entries });
    }
    loaded
}

/// Builds one deffile's program (with its includes) from `source`, reporting parse errors to `warn`.
pub fn build_program(source: &dyn Source, name: &str, warn: &mut dyn FnMut(&str)) -> Program {
    Loader { source, files: HashMap::new() }.build_program(name, warn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_are_found_anywhere() {
        let src = "#include \"gadget.h\"\n// #include \"commented.h\"\n#include\t\"a b.h\"\n#include\"none.h\"\n#include \"\"";
        assert_eq!(include_names(src), ["gadget.h", "commented.h", "a b.h"]);
    }

    #[test]
    fn paths_normalize_like_get_full_path() {
        assert_eq!(normalize("gadget.h"), "gadget.h");
        assert_eq!(normalize(".\\inc\\..\\x.h"), "x.h");
        assert_eq!(normalize("../share/x.h"), "../share/x.h");
        assert_eq!(normalize("a//b/./c"), "a/b/c");
    }

    #[test]
    fn type_files() {
        assert_eq!(is_type_file("weapon.awi"), Some("weapon"));
        assert_eq!(is_type_file("Weapon.AWI"), Some("Weapon"));
        assert_eq!(is_type_file("bulletweapon_old.awi"), None);
        assert_eq!(is_type_file("maptable_BKP.awi"), None);
        assert_eq!(is_type_file("gadget.h"), None);
        assert_eq!(is_type_file("x.awix"), None);
    }
}
