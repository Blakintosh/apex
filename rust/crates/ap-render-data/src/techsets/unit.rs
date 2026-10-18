//! One preprocessed and parsed techsetdef translation unit (a file with its includes, for one material type) and its
//! symbol table (C# `TechsetUnit`). A later declaration of the same (type, name) replaces an earlier one, and a patch
//! `Type("name").key = v` is merged into the block it names. `Technique` and `TechniqueTemplate` share one namespace,
//! so either can inherit from the other.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::syntax::{TsBlock, TsFields, TsValue};

/// Parents deeper than this are treated as missing (a cycle the identity check doesn't catch).
const MAX_DEPTH: usize = 32;

pub(crate) struct TechsetUnit {
    blocks: Vec<TsBlock>,
    symbols: HashMap<(String, String), usize>,
    /// Parser and resolver warnings. Resolving adds to them, including after the unit is built (a state compiled
    /// on demand), hence the lock.
    warnings: Mutex<Vec<String>>,
}

/// The namespace a block type declares into.
pub(crate) fn category(ty: &str) -> &str {
    if ty == "Technique" || ty == "TechniqueTemplate" { "Technique" } else { ty }
}

impl TechsetUnit {
    pub fn new(parsed: Vec<TsBlock>, mut warnings: Vec<String>) -> Self {
        let mut blocks: Vec<TsBlock> = Vec::new();
        let mut by_key: HashMap<(String, String), usize> = HashMap::new();
        let mut symbols = HashMap::new();
        for b in parsed {
            let key = (b.ty.clone(), b.name().to_owned());
            if b.is_patch {
                match by_key.get(&key) {
                    Some(&target) => blocks[target].body.extend(b.body),
                    None => warnings.push(format!(
                        "{}(\"{}\").{}: patch target not declared",
                        b.ty,
                        b.name(),
                        b.body.first().map_or("", |s| s.key.as_str())
                    )),
                }
                continue;
            }
            by_key.insert(key, blocks.len());
            for name in b.names() {
                symbols.insert((category(&b.ty).to_owned(), name.to_owned()), blocks.len());
            }
            blocks.push(b);
        }
        TechsetUnit { blocks, symbols, warnings: Mutex::new(warnings) }
    }

    pub fn warn(&self, message: String) {
        self.warnings.lock().unwrap_or_else(PoisonError::into_inner).push(message);
    }

    pub fn warnings(&self) -> Vec<String> {
        self.warnings.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn find(&self, ty: &str, name: &str) -> Option<usize> {
        self.symbols.get(&(category(ty).to_owned(), name.to_owned())).copied()
    }

    /// The last declaration of each (type, name), in declaration order: a block one of whose names no later block
    /// takes.
    pub fn declarations(&self) -> impl Iterator<Item = (usize, &TsBlock)> {
        self.blocks.iter().enumerate().filter(|(i, b)| b.names().into_iter().any(|n| self.find(&b.ty, n) == Some(*i)))
    }

    /// A block's fields after applying its parent chain.
    pub fn resolve(&self, index: usize) -> TsFields {
        self.resolve_at(index, 0)
    }

    fn resolve_at(&self, index: usize, depth: usize) -> TsFields {
        let block = &self.blocks[index];
        let parent = block.parent.as_deref().filter(|_| depth < MAX_DEPTH).and_then(|p| self.find(&block.ty, p));
        let mut fields = match parent {
            Some(p) if p != index => self.resolve_at(p, depth + 1),
            _ => {
                if let Some(p) = &block.parent {
                    self.warn(format!("{}(\"{}\"): parent \"{p}\" not found", block.ty, block.name()));
                }
                TsFields::default()
            }
        };
        fields.apply(&block.body);
        fields
    }

    /// A named element of `ty`, resolved; `None` when there is none.
    pub fn resolve_named(&self, ty: &str, name: &str) -> Option<TsFields> {
        self.find(ty, name).map(|i| self.resolve(i))
    }

    /// An inline constructor value `Type() [: "parent"] { body }`, resolved.
    pub fn resolve_inline(&self, ty: &str, call: &TsValue) -> TsFields {
        let mut fields = match call.parent.as_deref().map(|p| (p, self.resolve_named(ty, p))) {
            Some((_, Some(parent))) => parent,
            Some((p, None)) => {
                self.warn(format!("{ty}(): parent \"{p}\" not found"));
                TsFields::default()
            }
            None => TsFields::default(),
        };
        if let Some(body) = &call.body {
            fields.apply(body);
        }
        fields
    }
}
