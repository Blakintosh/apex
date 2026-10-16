//! One shader stage made from DXBC (APE's cached bytecode, read from the user's install at run time), its reflection,
//! and the per-device cache that makes each distinct bytecode once (C# `ShaderProgram`, `ShaderCache`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context as _, Result, bail};
use ap_render_data::shaders::DxbcReflection;
use windows::Win32::Graphics::Direct3D11::*;

/// Which pipeline stage a program runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    Vertex = 0,
    Hull = 1,
    Domain = 2,
    Geometry = 3,
    Pixel = 4,
    Compute = 5,
}

impl Stage {
    pub const COUNT: usize = 6;
}

/// The device object of a program.
#[derive(Clone)]
pub enum ShaderObject {
    Vertex(ID3D11VertexShader),
    Hull(ID3D11HullShader),
    Domain(ID3D11DomainShader),
    Geometry(ID3D11GeometryShader),
    Pixel(ID3D11PixelShader),
    Compute(ID3D11ComputeShader),
}

pub struct ShaderProgram {
    pub name: String,
    pub stage: Stage,
    pub bytecode: Vec<u8>,
    pub reflection: DxbcReflection,
    /// `[numthreads]` of a compute shader, else zeros.
    pub thread_group: (u32, u32, u32),
    /// The container's own 16-byte checksum (identical bytecode, identical checksum).
    pub checksum: [u8; 16],
    pub object: ShaderObject,
}

impl ShaderProgram {
    /// Makes the stage object from a DXBC container.
    pub fn create(device: &ID3D11Device, dxbc: &[u8], name: &str) -> Result<ShaderProgram> {
        if dxbc.len() < 32 || &dxbc[..4] != b"DXBC" {
            bail!("{name}: not a DXBC container");
        }
        let reflection = DxbcReflection::parse(dxbc).with_context(|| format!("{name}: reflection"))?;
        let stage = stage_of(reflection.program_type).with_context(|| format!("{name}: unknown program type {:#x}", reflection.program_type))?;
        let thread_group = if stage == Stage::Compute { thread_group(dxbc).unwrap_or((1, 1, 1)) } else { (0, 0, 0) };
        let object = make(device, stage, dxbc).with_context(|| format!("{name}: creating the {stage:?} shader"))?;
        if let Some(child) = object_interface(&object) {
            crate::gpu::set_name(&child, name);
        }
        let mut checksum = [0u8; 16];
        checksum.copy_from_slice(&dxbc[4..20]);
        Ok(ShaderProgram { name: name.to_owned(), stage, bytecode: dxbc.to_vec(), reflection, thread_group, checksum, object })
    }
}

fn object_interface(o: &ShaderObject) -> Option<ID3D11DeviceChild> {
    use windows::core::Interface;
    match o {
        ShaderObject::Vertex(s) => s.cast().ok(),
        ShaderObject::Hull(s) => s.cast().ok(),
        ShaderObject::Domain(s) => s.cast().ok(),
        ShaderObject::Geometry(s) => s.cast().ok(),
        ShaderObject::Pixel(s) => s.cast().ok(),
        ShaderObject::Compute(s) => s.cast().ok(),
    }
}

/// The stage of an RDEF program type (`0xFFFF` PS, `0xFFFE` VS, `0x4753` GS, `0x4853` HS, `0x4453` DS, `0x4353` CS).
pub fn stage_of(program_type: u16) -> Option<Stage> {
    Some(match program_type {
        0xFFFF => Stage::Pixel,
        0xFFFE => Stage::Vertex,
        0x4753 => Stage::Geometry,
        0x4853 => Stage::Hull,
        0x4453 => Stage::Domain,
        0x4353 => Stage::Compute,
        _ => return None,
    })
}

fn make(device: &ID3D11Device, stage: Stage, code: &[u8]) -> Result<ShaderObject> {
    // SAFETY (all arms): `code` is a DXBC container that outlives the call; the out-parameters are valid.
    Ok(match stage {
        Stage::Vertex => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreateVertexShader(code, None, Some(&mut s)) }?;
            ShaderObject::Vertex(s.context("no shader")?)
        }
        Stage::Hull => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreateHullShader(code, None, Some(&mut s)) }?;
            ShaderObject::Hull(s.context("no shader")?)
        }
        Stage::Domain => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreateDomainShader(code, None, Some(&mut s)) }?;
            ShaderObject::Domain(s.context("no shader")?)
        }
        Stage::Geometry => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreateGeometryShader(code, None, Some(&mut s)) }?;
            ShaderObject::Geometry(s.context("no shader")?)
        }
        Stage::Pixel => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreatePixelShader(code, None, Some(&mut s)) }?;
            ShaderObject::Pixel(s.context("no shader")?)
        }
        Stage::Compute => {
            let mut s = None;
            // SAFETY: see above.
            unsafe { device.CreateComputeShader(code, None, Some(&mut s)) }?;
            ShaderObject::Compute(s.context("no shader")?)
        }
    })
}

/// The chunks of a DXBC container: (fourcc, body).
pub fn dxbc_chunks(dxbc: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let u32_at = |o: usize| dxbc.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut out = Vec::new();
    let Some(count) = u32_at(28) else { return out };
    for i in 0..count as usize {
        let Some(off) = u32_at(32 + i * 4).map(|o| o as usize) else { break };
        let (Some(tag), Some(size)) = (dxbc.get(off..off + 4), u32_at(off + 4)) else { break };
        let Some(body) = dxbc.get(off + 8..off + 8 + size as usize) else { break };
        out.push(([tag[0], tag[1], tag[2], tag[3]], body));
    }
    out
}

/// `[numthreads(x, y, z)]`: the `dcl_thread_group` instruction of a compute shader's SHEX/SHDR chunk.
pub fn thread_group(dxbc: &[u8]) -> Option<(u32, u32, u32)> {
    let (_, code) = dxbc_chunks(dxbc).into_iter().find(|(t, _)| t == b"SHEX" || t == b"SHDR")?;
    let tok = |i: usize| code.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let total = tok(1)? as usize;
    let mut i = 2usize;
    while i < total {
        let t = tok(i)?;
        let opcode = t & 0x7FF;
        let len = if opcode == 0x35 { tok(i + 1)? as usize } else { ((t >> 24) & 0x7F) as usize };
        if opcode == 0x9B {
            return Some((tok(i + 1)?, tok(i + 2)?, tok(i + 3)?));
        }
        if len == 0 {
            return None;
        }
        i += len;
    }
    None
}

/// The programs of one device: by caller key, and by bytecode (4,719 deps map to 3,938 blobs, made once each).
#[derive(Default)]
pub struct ProgramCache {
    by_key: RefCell<HashMap<String, Rc<ShaderProgram>>>,
    by_code: RefCell<HashMap<[u8; 16], Vec<Rc<ShaderProgram>>>>,
}

impl ProgramCache {
    pub fn get(&self, key: &str) -> Option<Rc<ShaderProgram>> {
        self.by_key.borrow().get(key).cloned()
    }

    /// The program for `key`, made from `load()`'s bytecode on first use.
    pub fn get_or_create(&self, device: &ID3D11Device, key: &str, load: impl FnOnce() -> Result<Vec<u8>>) -> Result<Rc<ShaderProgram>> {
        if let Some(p) = self.get(key) {
            return Ok(p);
        }
        let dxbc = load()?;
        self.add(device, key, &dxbc)
    }

    /// Registers bytecode under `key`, sharing the program of identical bytecode.
    pub fn add(&self, device: &ID3D11Device, key: &str, dxbc: &[u8]) -> Result<Rc<ShaderProgram>> {
        if let Some(p) = self.get(key) {
            return Ok(p);
        }
        let mut checksum = [0u8; 16];
        checksum.copy_from_slice(dxbc.get(4..20).context("not a DXBC container")?);
        let shared = self.by_code.borrow().get(&checksum).and_then(|list| list.iter().find(|p| p.bytecode == dxbc).cloned());
        let program = match shared {
            Some(p) => p,
            None => {
                let p = Rc::new(ShaderProgram::create(device, dxbc, key)?);
                self.by_code.borrow_mut().entry(checksum).or_default().push(p.clone());
                p
            }
        };
        self.by_key.borrow_mut().insert(key.to_owned(), program.clone());
        Ok(program)
    }

    /// Distinct programs made.
    pub fn len(&self) -> usize {
        self.by_code.borrow().values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
