//! DXBC reflection without d3dcompiler (C# `DxbcReflection`): the parts of a container Apex binds by, read from the
//! RDEF chunk (resource bindings, constant buffer layouts with the used flags) and ISGN/OSGN (signatures). It is what
//! APE gets from `D3DReflect` (materials.md §3). Every read is bounds-checked: a malformed container is an error,
//! never a panic.

use super::deps::ascii_string;

/// `D3D_SHADER_INPUT_TYPE` of a bound resource (the numbers match D3D).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderInputType {
    CBuffer,
    TBuffer,
    Texture,
    Sampler,
    UavRwTyped,
    Structured,
    UavRwStructured,
    ByteAddress,
    UavRwByteAddress,
    UavAppendStructured,
    UavConsumeStructured,
    UavRwStructuredWithCounter,
    /// A value D3D11 doesn't define.
    Other(u32),
}

impl ShaderInputType {
    pub fn from_raw(v: u32) -> Self {
        use ShaderInputType::*;
        [
            CBuffer,
            TBuffer,
            Texture,
            Sampler,
            UavRwTyped,
            Structured,
            UavRwStructured,
            ByteAddress,
            UavRwByteAddress,
            UavAppendStructured,
            UavConsumeStructured,
            UavRwStructuredWithCounter,
        ]
        .get(v as usize)
        .copied()
        .unwrap_or(Other(v))
    }

    pub fn raw(self) -> u32 {
        match self {
            ShaderInputType::Other(v) => v,
            known => (0..12).find(|&v| ShaderInputType::from_raw(v) == known).unwrap_or(0),
        }
    }

    /// A shader resource view: a texture, tbuffer, structured or byte-address buffer.
    pub fn is_srv(self) -> bool {
        matches!(
            self,
            ShaderInputType::Texture | ShaderInputType::TBuffer | ShaderInputType::Structured | ShaderInputType::ByteAddress
        )
    }
}

/// `D3D_SRV_DIMENSION` of a bound resource, as D3D numbers it (0 unknown, 1 buffer, 2 1D, 3 1D array, 4 2D, 5 2D
/// array, 6 2DMS, 7 2DMS array, 8 3D, 9 cube, 10 cube array, 11 bufferex).
pub type ShaderResourceDimension = u32;

/// `D3D_SHADER_VARIABLE_TYPE`: the subset material constants use, and the raw value otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderVariableType {
    Void,
    Bool,
    Int,
    Float,
    UInt,
    Double,
    Other(u16),
}

impl ShaderVariableType {
    pub fn from_raw(v: u16) -> Self {
        match v {
            0 => ShaderVariableType::Void,
            1 => ShaderVariableType::Bool,
            2 => ShaderVariableType::Int,
            3 => ShaderVariableType::Float,
            19 => ShaderVariableType::UInt,
            39 => ShaderVariableType::Double,
            other => ShaderVariableType::Other(other),
        }
    }

    pub fn raw(self) -> u16 {
        match self {
            ShaderVariableType::Void => 0,
            ShaderVariableType::Bool => 1,
            ShaderVariableType::Int => 2,
            ShaderVariableType::Float => 3,
            ShaderVariableType::UInt => 19,
            ShaderVariableType::Double => 39,
            ShaderVariableType::Other(v) => v,
        }
    }
}

/// A resource binding from RDEF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderResourceBinding {
    pub name: String,
    pub kind: ShaderInputType,
    pub dimension: ShaderResourceDimension,
    pub bind_point: i32,
    pub bind_count: i32,
    pub flags: u32,
    pub return_type: i32,
    pub num_samples: i32,
}

/// A constant buffer variable. `is_used` is `D3D_SVF_USED`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderVariable {
    pub name: String,
    pub start_offset: i32,
    pub size: i32,
    pub is_used: bool,
    pub type_class: u16,
    pub kind: ShaderVariableType,
    pub rows: u16,
    pub columns: u16,
    pub elements: u16,
}

/// A constant buffer and its variables. `kind` is `D3D_CBUFFER_TYPE` (0 a cbuffer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderConstantBuffer {
    pub name: String,
    pub size: i32,
    pub kind: i32,
    pub variables: Vec<ShaderVariable>,
}

impl ShaderConstantBuffer {
    pub fn find(&self, name: &str) -> Option<&ShaderVariable> {
        self.variables.iter().find(|v| v.name == name)
    }
}

/// An input or output signature element (ISGN/OSGN).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderSignatureElement {
    /// The geometry shader output stream (OSG5; 0 elsewhere).
    pub stream: u32,
    pub semantic_name: String,
    pub semantic_index: i32,
    pub system_value: i32,
    pub component_type: i32,
    pub register: i32,
    pub mask: u8,
    pub read_write_mask: u8,
}

/// The reflection of one DXBC container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DxbcReflection {
    pub major_version: u8,
    pub minor_version: u8,
    /// The D3D program type from RDEF (0xFFFF pixel, 0xFFFE vertex, 0x4353 compute, ...).
    pub program_type: u16,
    pub bindings: Vec<ShaderResourceBinding>,
    pub constant_buffers: Vec<ShaderConstantBuffer>,
    pub inputs: Vec<ShaderSignatureElement>,
    pub outputs: Vec<ShaderSignatureElement>,
}

/// Why a container couldn't be reflected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct DxbcError(pub String);

/// Bounds-checked little-endian reads over one chunk.
struct Chunk<'a>(&'a [u8]);

impl<'a> Chunk<'a> {
    fn bytes(&self, at: usize, n: usize) -> Result<&'a [u8], DxbcError> {
        at.checked_add(n)
            .and_then(|end| self.0.get(at..end))
            .ok_or_else(|| DxbcError(format!("DXBC read of {n} bytes at 0x{at:x} runs past its chunk ({} bytes).", self.0.len())))
    }

    fn i32(&self, at: usize) -> Result<i32, DxbcError> {
        let b = self.bytes(at, 4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u16(&self, at: usize) -> Result<u16, DxbcError> {
        let b = self.bytes(at, 2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u8(&self, at: usize) -> Result<u8, DxbcError> {
        Ok(self.bytes(at, 1)?[0])
    }

    /// An offset or count field: negative is malformed.
    fn index(&self, at: usize) -> Result<usize, DxbcError> {
        let v = self.i32(at)?;
        usize::try_from(v).map_err(|_| DxbcError(format!("DXBC field at 0x{at:x} is negative ({v}).")))
    }

    /// A NUL-terminated ASCII string at `at` (to the chunk's end when unterminated).
    fn str(&self, at: usize) -> Result<String, DxbcError> {
        let tail = self.0.get(at..).ok_or_else(|| DxbcError(format!("DXBC string at 0x{at:x} is outside its chunk.")))?;
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        Ok(ascii_string(&tail[..end]))
    }
}

/// The body of every chunk of a container, by tag, in chunk order.
/// A chunk's tag and body.
pub(crate) type RawChunk<'a> = ([u8; 4], &'a [u8]);

pub(crate) fn chunks(dxbc: &[u8]) -> Result<Vec<RawChunk<'_>>, DxbcError> {
    if dxbc.len() < 32 || &dxbc[..4] != b"DXBC" {
        return Err(DxbcError("Not a DXBC container.".into()));
    }
    let c = Chunk(dxbc);
    let count = c.index(28)?;
    let mut out = Vec::new();
    for i in 0..count {
        let off = c.index(32 + 4 * i)?;
        let tag = c.bytes(off, 4)?;
        let size = c.index(off + 4)?;
        let body = c.bytes(off + 8, size)?;
        out.push(([tag[0], tag[1], tag[2], tag[3]], body));
    }
    Ok(out)
}

impl DxbcReflection {
    /// The binding named `name`, if bound.
    pub fn find_binding(&self, name: &str) -> Option<&ShaderResourceBinding> {
        self.bindings.iter().find(|b| b.name == name)
    }

    /// The constant buffer named `name` (e.g. `$Globals`).
    pub fn find_constant_buffer(&self, name: &str) -> Option<&ShaderConstantBuffer> {
        self.constant_buffers.iter().find(|c| c.name == name)
    }

    /// Parses a DXBC container. The last RDEF, ISGN and OSGN/OSG5 chunk wins, as in the C#.
    pub fn parse(dxbc: &[u8]) -> Result<DxbcReflection, DxbcError> {
        let (mut rdef, mut isgn, mut osgn) = (None, None, None);
        for (tag, body) in chunks(dxbc)? {
            match &tag {
                b"RDEF" => rdef = Some(body),
                b"ISGN" => isgn = Some((body, false)),
                b"OSGN" => osgn = Some((body, false)),
                // A stream-out geometry shader's outputs: each element leads with its stream. The C# read these with
                // OSGN's layout, getting garbage or a throw (ap_rnd_fix_osg5_signatures).
                b"OSG5" => osgn = Some((body, true)),
                _ => {}
            }
        }
        let rdef = Chunk(rdef.filter(|b| !b.is_empty()).ok_or_else(|| DxbcError("DXBC container has no RDEF chunk.".into()))?);
        let (cb_count, cb_offset) = (rdef.index(0)?, rdef.index(4)?);
        let (bind_count, bind_offset) = (rdef.index(8)?, rdef.index(12)?);
        let (minor, major) = (rdef.u8(16)?, rdef.u8(17)?);
        let program_type = rdef.u16(18)?;

        let mut bindings = Vec::new();
        for i in 0..bind_count {
            let b = bind_offset + 32 * i;
            bindings.push(ShaderResourceBinding {
                name: rdef.str(rdef.index(b)?)?,
                kind: ShaderInputType::from_raw(rdef.i32(b + 4)? as u32),
                dimension: rdef.i32(b + 12)? as u32,
                bind_point: rdef.i32(b + 20)?,
                bind_count: rdef.i32(b + 24)?,
                flags: rdef.i32(b + 28)? as u32,
                return_type: rdef.i32(b + 8)?,
                num_samples: rdef.i32(b + 16)?,
            });
        }

        let var_stride = if major >= 5 { 40 } else { 24 };
        let mut constant_buffers = Vec::new();
        for i in 0..cb_count {
            let c = cb_offset + 24 * i;
            let (var_count, var_offset) = (rdef.index(c + 4)?, rdef.index(c + 8)?);
            let mut variables = Vec::new();
            for v in 0..var_count {
                let d = var_offset + var_stride * v;
                let t = rdef.index(d + 16)?;
                variables.push(ShaderVariable {
                    name: rdef.str(rdef.index(d)?)?,
                    start_offset: rdef.i32(d + 4)?,
                    size: rdef.i32(d + 8)?,
                    is_used: rdef.i32(d + 12)? & 2 != 0,
                    type_class: rdef.u16(t)?,
                    kind: ShaderVariableType::from_raw(rdef.u16(t + 2)?),
                    rows: rdef.u16(t + 4)?,
                    columns: rdef.u16(t + 6)?,
                    elements: rdef.u16(t + 8)?,
                });
            }
            constant_buffers.push(ShaderConstantBuffer {
                name: rdef.str(rdef.index(c)?)?,
                size: rdef.i32(c + 12)?,
                kind: rdef.i32(c + 20)?,
                variables,
            });
        }

        let sig = |body: Option<(&[u8], bool)>| match body {
            Some((b, streams)) if !b.is_empty() => parse_signature(&Chunk(b), streams),
            _ => Ok(Vec::new()),
        };
        Ok(DxbcReflection {
            major_version: major,
            minor_version: minor,
            program_type,
            bindings,
            constant_buffers,
            inputs: sig(isgn)?,
            outputs: sig(osgn)?,
        })
    }
}

/// A signature chunk: a count and an unused word, then 24-byte elements (28 with a leading stream index).
fn parse_signature(chunk: &Chunk<'_>, streams: bool) -> Result<Vec<ShaderSignatureElement>, DxbcError> {
    let count = chunk.index(0)?;
    let stride = if streams { 28 } else { 24 };
    let mut list = Vec::new();
    for i in 0..count {
        let at = 8 + stride * i;
        let e = if streams { at + 4 } else { at };
        list.push(ShaderSignatureElement {
            stream: if streams { chunk.i32(at)? as u32 } else { 0 },
            semantic_name: chunk.str(chunk.index(e)?)?,
            semantic_index: chunk.i32(e + 4)?,
            system_value: chunk.i32(e + 8)?,
            component_type: chunk.i32(e + 12)?,
            register: chunk.i32(e + 16)?,
            mask: chunk.u8(e + 20)?,
            read_write_mask: chunk.u8(e + 21)?,
        });
    }
    Ok(list)
}
