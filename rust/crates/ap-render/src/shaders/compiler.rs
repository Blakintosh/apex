//! `D3DCompile` behind the data layer's [`ShaderCompiler`]: how a custom techset source without a current cache build
//! gets compiled (APE's recipe lives in `ap_render_data::shaders::compile_source`; this is only the call).

use std::cell::RefCell;
use std::ffi::{CString, c_void};
use std::path::PathBuf;

use ap_render_data::shaders::{CompileFailure, CompileInput, CompileOutput, ShaderCompiler, ShaderIncludes};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_INCLUDE_TYPE, D3D_SHADER_MACRO, ID3DBlob, ID3DInclude, ID3DInclude_Impl};
use windows::core::PCSTR;

/// The compiler in d3dcompiler_47 (part of Windows).
#[derive(Clone, Copy, Debug, Default)]
pub struct D3DCompiler;

/// A buffer handed to the compiler: its address, the file it holds, the bytes.
type OpenFile = (usize, PathBuf, Box<[u8]>);

/// Bridges D3D's `ID3DInclude` to the data layer's include resolver.
struct Bridge<'a> {
    includes: RefCell<&'a mut dyn ShaderIncludes>,
    /// Every buffer handed to the compiler (its address, the file it holds), alive until `Close`.
    open: RefCell<Vec<OpenFile>>,
    error: RefCell<Option<String>>,
}

impl ID3DInclude_Impl for Bridge<'_> {
    fn Open(&self, _: D3D_INCLUDE_TYPE, file_name: &PCSTR, parent: *const c_void, data: *mut *mut c_void, bytes: *mut u32) -> windows::core::Result<()> {
        // SAFETY: the compiler passes a NUL-terminated file name.
        let name = unsafe { file_name.to_string() }.unwrap_or_default();
        let parent_path = self.open.borrow().iter().find(|(p, _, _)| *p == parent as usize).map(|(_, path, _)| path.clone());
        let opened = self.includes.borrow_mut().open(&name, parent_path.as_deref());
        match opened {
            Ok(file) => {
                let buffer: Box<[u8]> = file.bytes.into_boxed_slice();
                let ptr = buffer.as_ptr() as usize;
                // SAFETY: the out-parameters are valid for the call; the buffer stays alive in `open` until `Close`.
                unsafe {
                    *data = ptr as *mut c_void;
                    *bytes = buffer.len() as u32;
                }
                self.open.borrow_mut().push((ptr, file.path, buffer));
                Ok(())
            }
            Err(message) => {
                *self.error.borrow_mut() = Some(message.clone());
                Err(windows::core::Error::new(E_FAIL, message))
            }
        }
    }

    fn Close(&self, data: *const c_void) -> windows::core::Result<()> {
        self.open.borrow_mut().retain(|(p, _, _)| *p != data as usize);
        Ok(())
    }
}

fn blob_text(blob: Option<&ID3DBlob>) -> Option<String> {
    let b = blob?;
    // SAFETY: the blob owns this many bytes at this pointer.
    let bytes = unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()) };
    let text = String::from_utf8_lossy(bytes).trim_end_matches('\0').to_owned();
    (!text.trim().is_empty()).then_some(text)
}

impl ShaderCompiler for D3DCompiler {
    fn compile(&self, input: &CompileInput<'_>, includes: &mut dyn ShaderIncludes) -> Result<CompileOutput, CompileFailure> {
        let fail = |log: String| CompileFailure { log: Some(log) };
        let cstr = |s: &str| CString::new(s).map_err(|_| fail(format!("a NUL in '{s}'")));
        let names: Vec<(CString, CString)> =
            input.macros.iter().map(|m| Ok((cstr(&m.name)?, cstr(&m.value)?))).collect::<Result<_, CompileFailure>>()?;
        let mut macros: Vec<D3D_SHADER_MACRO> =
            names.iter().map(|(n, v)| D3D_SHADER_MACRO { Name: PCSTR(n.as_ptr().cast()), Definition: PCSTR(v.as_ptr().cast()) }).collect();
        macros.push(D3D_SHADER_MACRO::default());
        let source_name = cstr(&input.source_name.to_string_lossy())?;
        let entry = cstr(input.entry_point)?;
        let profile = cstr(input.profile)?;
        let bridge = Bridge { includes: RefCell::new(includes), open: RefCell::new(Vec::new()), error: RefCell::new(None) };
        let include = ID3DInclude::new(&bridge);
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: the source, macros (NUL-terminated list), names and include bridge all outlive the call; the
        // out-parameters are valid.
        let result = unsafe {
            D3DCompile(
                input.source.as_ptr().cast(),
                input.source.len(),
                PCSTR(source_name.as_ptr().cast()),
                Some(macros.as_ptr()),
                &*include,
                PCSTR(entry.as_ptr().cast()),
                PCSTR(profile.as_ptr().cast()),
                input.flags,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let log = blob_text(errors.as_ref());
        match (result, code) {
            (Ok(()), Some(blob)) => {
                // SAFETY: the blob owns this many bytes at this pointer.
                let bytecode = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec();
                Ok(CompileOutput { bytecode, log })
            }
            (r, _) => {
                let mut text = log.unwrap_or_default();
                if let Some(e) = bridge.error.borrow().as_ref() {
                    text.push_str(&format!("\n{e}"));
                }
                if text.trim().is_empty()
                    && let Err(e) = r
                {
                    text = e.message();
                }
                Err(CompileFailure { log: Some(text) })
            }
        }
    }
}

/// Compiles an HLSL string with no includes (the line overlay's pass-through shader).
pub fn compile_inline(source: &str, entry: &str, profile: &str) -> anyhow::Result<Vec<u8>> {
    let entry = CString::new(entry)?;
    let profile = CString::new(profile)?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names outlive the call; out-parameters are valid.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(profile.as_ptr().cast()),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    match (result, code) {
        (Ok(()), Some(blob)) => {
            // SAFETY: the blob owns this many bytes at this pointer.
            Ok(unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec())
        }
        _ => Err(anyhow::anyhow!("inline shader: {}", blob_text(errors.as_ref()).unwrap_or_default())),
    }
}
