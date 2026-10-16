//! A builder for small synthetic DXBC containers (RDEF, signatures, a program chunk), so the reflection, binding and
//! cache tests run without anyone's compiled shaders.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test helpers: a failed unwrap is a failed test")]

/// A constant buffer variable to write.
pub struct Var {
    pub name: &'static str,
    pub offset: u32,
    pub size: u32,
    pub used: bool,
    /// D3D_SHADER_VARIABLE_TYPE (1 bool, 2 int, 3 float, 19 uint).
    pub ty: u16,
    pub rows: u16,
    pub columns: u16,
}

pub fn var(name: &'static str, offset: u32, size: u32, used: bool, ty: u16, rows: u16, columns: u16) -> Var {
    Var { name, offset, size, used, ty, rows, columns }
}

/// A constant buffer to write.
pub struct Cb {
    pub name: &'static str,
    pub size: u32,
    /// D3D_CBUFFER_TYPE (0 cbuffer).
    pub kind: u32,
    pub vars: Vec<Var>,
}

/// A resource binding to write: (name, D3D_SHADER_INPUT_TYPE, bind point).
pub type Bind = (&'static str, u32, u32);

/// A signature element: (semantic, index, register, mask).
pub type Sig = (&'static str, u32, u32, u8);

#[derive(Default)]
pub struct Container {
    pub major: u8,
    pub program_type: u16,
    pub binds: Vec<Bind>,
    pub cbs: Vec<Cb>,
    pub inputs: Vec<Sig>,
    pub outputs: Vec<Sig>,
    /// Output signature as OSG5 (stream-out geometry shader), each element on stream 0.
    pub osg5: bool,
    /// Program tokens (SHEX) after the version and length words.
    pub program: Vec<u32>,
    /// Leave RDEF out.
    pub no_rdef: bool,
}

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn rdef(c: &Container) -> Vec<u8> {
    // Layout: header (28) | bindings (32 each) | cbuffers (24 each) | variables (40 each) | types (36 each) | strings.
    let header = 28u32;
    let bind_at = header;
    let cb_at = bind_at + 32 * c.binds.len() as u32;
    let nvars: usize = c.cbs.iter().map(|cb| cb.vars.len()).sum();
    let var_at = cb_at + 24 * c.cbs.len() as u32;
    let type_at = var_at + 40 * nvars as u32;
    let str_at = type_at + 36 * nvars as u32;
    let mut strings: Vec<u8> = Vec::new();
    let mut string = |s: &str| {
        let at = str_at + strings.len() as u32;
        strings.extend_from_slice(s.as_bytes());
        strings.push(0);
        at
    };
    let mut out = Vec::new();
    put(&mut out, c.cbs.len() as u32);
    put(&mut out, cb_at);
    put(&mut out, c.binds.len() as u32);
    put(&mut out, bind_at);
    out.push(0);
    out.push(c.major);
    out.extend_from_slice(&c.program_type.to_le_bytes());
    put(&mut out, 0);
    put(&mut out, 0);
    for (name, ty, bp) in &c.binds {
        let n = string(name);
        for v in [n, *ty, 5, if *ty == 2 { 4 } else { 0 }, u32::MAX, *bp, 1, 0] {
            put(&mut out, v);
        }
    }
    let mut v_index = 0u32;
    for cb in &c.cbs {
        let n = string(cb.name);
        for v in [n, cb.vars.len() as u32, var_at + 40 * v_index, cb.size, 0, cb.kind] {
            put(&mut out, v);
        }
        v_index += cb.vars.len() as u32;
    }
    let mut t_index = 0u32;
    for cb in &c.cbs {
        for v in &cb.vars {
            let n = string(v.name);
            for w in [n, v.offset, v.size, if v.used { 2 } else { 0 }, type_at + 36 * t_index, 0, 0, 0, 0, 0] {
                put(&mut out, w);
            }
            t_index += 1;
        }
    }
    for cb in &c.cbs {
        for v in &cb.vars {
            let class: u16 = if v.rows > 1 { 3 } else if v.columns > 1 { 1 } else { 0 };
            for h in [class, v.ty, v.rows, v.columns, 0, 0] {
                out.extend_from_slice(&h.to_le_bytes());
            }
            out.extend_from_slice(&[0u8; 24]);
        }
    }
    out.extend_from_slice(&strings);
    out
}

fn signature(list: &[Sig], streams: bool) -> Vec<u8> {
    let stride = if streams { 28 } else { 24 };
    let str_at = 8 + stride * list.len() as u32;
    let mut strings = Vec::new();
    let mut out = Vec::new();
    put(&mut out, list.len() as u32);
    put(&mut out, 8);
    for (name, index, register, mask) in list {
        if streams {
            put(&mut out, 0);
        }
        put(&mut out, str_at + strings.len() as u32);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        for v in [*index, 0, 3, *register] {
            put(&mut out, v);
        }
        out.extend_from_slice(&[*mask, *mask, 0, 0]);
    }
    out.extend_from_slice(&strings);
    out
}

impl Container {
    /// The container's bytes.
    pub fn build(&self) -> Vec<u8> {
        let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
        if !self.no_rdef {
            chunks.push((b"RDEF", rdef(self)));
        }
        chunks.push((b"ISGN", signature(&self.inputs, false)));
        chunks.push((if self.osg5 { b"OSG5" } else { b"OSGN" }, signature(&self.outputs, self.osg5)));
        let mut shex = Vec::new();
        put(&mut shex, 0x0005_0050);
        put(&mut shex, 2 + self.program.len() as u32);
        for t in &self.program {
            put(&mut shex, *t);
        }
        chunks.push((b"SHEX", shex));

        let mut out = Vec::new();
        out.extend_from_slice(b"DXBC");
        out.extend_from_slice(&[0u8; 16]);
        put(&mut out, 1);
        let table = 32 + 4 * chunks.len() as u32;
        let total = table + chunks.iter().map(|(_, b)| 8 + b.len() as u32).sum::<u32>();
        put(&mut out, total);
        put(&mut out, chunks.len() as u32);
        let mut at = table;
        for (_, body) in &chunks {
            put(&mut out, at);
            at += 8 + body.len() as u32;
        }
        for (tag, body) in &chunks {
            out.extend_from_slice(&tag[..]);
            put(&mut out, body.len() as u32);
            out.extend_from_slice(body);
        }
        out
    }
}

/// A `cb<register>[<vec4>]` source operand token triple reading one component (select-1 mode).
pub fn cb_read(register: u32, vec4: u32, component: u32) -> [u32; 3] {
    // 4-component (2), select-1 (2 << 2), component at bits 4-5, type cb (8 << 12), 2D index (2 << 20), immediates.
    [2 | (2 << 2) | (component << 4) | (8 << 12) | (2 << 20), register, vec4]
}

/// The same operand with a relative second index (`cb[r][rN + k]`): an array read, not a scalar.
pub fn cb_read_relative(register: u32, vec4: u32, component: u32) -> [u32; 3] {
    let [t, r, v] = cb_read(register, vec4, component);
    [t | (2 << 25), r, v]
}
