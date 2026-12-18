//! A stand-in for the D3D compiler behind [`ShaderCompiler`]: it resolves `#include`s through the handler as
//! D3DCompile does, fails on `undefinedThing` with a compiler-shaped error, warns on `warnme`, and otherwise returns
//! a small DXBC whose program words hash every byte it read, so an edit anywhere gives different bytecode.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test helpers: a failed unwrap is a failed test")]

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ap_render_data::shaders::{
    CompileFailure, CompileInput, CompileOutput, ShaderCompiler, ShaderDefine, ShaderIncludes,
};

use super::dxbc::{Cb, Container, var};

#[derive(Default)]
pub struct FakeCompiler {
    pub compiles: AtomicUsize,
    /// The macro list of the last compile.
    pub last_macros: Mutex<Vec<ShaderDefine>>,
    /// Entry point, profile and flags of the last compile.
    pub last_call: Mutex<(String, String, u32)>,
}

fn includes_of(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("#include"))
        .filter_map(|r| r.trim().strip_prefix('"').and_then(|r| r.split('"').next()).map(str::to_owned))
        .collect()
}

impl ShaderCompiler for FakeCompiler {
    fn compile(&self, input: &CompileInput<'_>, includes: &mut dyn ShaderIncludes) -> Result<CompileOutput, CompileFailure> {
        self.compiles.fetch_add(1, Ordering::SeqCst);
        *self.last_macros.lock().unwrap() = input.macros.to_vec();
        *self.last_call.lock().unwrap() = (input.entry_point.to_owned(), input.profile.to_owned(), input.flags);
        let mut text = String::from_utf8_lossy(input.source).into_owned();
        let mut pending: Vec<(String, Option<std::path::PathBuf>)> = includes_of(&text).into_iter().map(|n| (n, None)).collect();
        while let Some((name, parent)) = pending.pop() {
            match includes.open(&name, parent.as_deref()) {
                Ok(file) => {
                    let body = String::from_utf8_lossy(&file.bytes).into_owned();
                    pending.extend(includes_of(&body).into_iter().map(|n| (n, Some(file.path.clone()))));
                    text.push_str(&body);
                }
                Err(message) => return Err(CompileFailure { log: Some(format!("{}(1,10): error X1507: {message}\n", input.source_name.display())) }),
            }
        }
        let name = input.source_name.display();
        if text.contains("undefinedThing") {
            return Err(CompileFailure {
                log: Some(format!("{name}(5,40): error X3004: undeclared identifier 'undefinedThing'\n\0")),
            });
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in text.bytes().chain(input.entry_point.bytes()) {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        let dxbc = Container {
            major: 5,
            program_type: if input.profile.starts_with("ps") { 0xFFFF } else { 0xFFFE },
            binds: vec![("$Globals", 0, 0)],
            cbs: vec![Cb { name: "$Globals", size: 16, kind: 0, vars: vec![var("gain", 0, 16, true, 3, 1, 4)] }],
            program: vec![(h >> 32) as u32 & !3, h as u32 & !3],
            ..Container::default()
        }
        .build();
        let log = text.contains("warnme").then(|| format!("{name}(2,5): warning X3206: implicit truncation of vector type\n"));
        Ok(CompileOutput { bytecode: dxbc, log })
    }
}

/// Sets a file's write time a little into the future, so a check by write time sees an edit even when the edit kept
/// the size and landed in the same timer tick.
pub fn touch(path: &Path, seconds: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(seconds)).unwrap();
}
