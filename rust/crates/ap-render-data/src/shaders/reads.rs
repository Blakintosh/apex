//! Whether a program reads one component of a constant buffer (C# `DxbcConstantReads`). RDEF only says whether a
//! top-level variable is used, and cb9 is one struct (`gScene`), so this looks at the program itself (the `SHEX` or
//! `SHDR` chunk) for a constant-buffer operand that names the register and vec4 with the component selected. It is
//! how the renderer tells a material that reads cb9 `time` (water, scrolling, pulsing) from a static one.

const OPERAND_CONSTANT_BUFFER: u32 = 8;

/// True when `dxbc` reads component `component` (0 = x … 3 = w) of `cb<register>[<vec4>]` at an immediate index.
/// False for a container without a program chunk.
pub fn reads_constant(dxbc: &[u8], register: u32, vec4: u32, component: u32) -> bool {
    let program = program_chunk(dxbc);
    let word = |at: usize| u32::from_le_bytes([program[at], program[at + 1], program[at + 2], program[at + 3]]);
    // The version and length tokens, then the instructions.
    let mut i = 8;
    while i + 12 <= program.len() {
        let token = word(i);
        // cb[r][rN + k] indexes one of the buffer's arrays (lights, cascades), not a scalar such as time.
        if is_constant_buffer_operand(token)
            && word(i + 4) == register
            && (token >> 25) & 7 == 0
            && word(i + 8) == vec4
            && selects(token, component)
        {
            return true;
        }
        i += 4;
    }
    false
}

/// A 4-component, 2D-indexed constant-buffer operand whose register index is an immediate.
fn is_constant_buffer_operand(token: u32) -> bool {
    token & 3 == 2 && (token >> 12) & 0xFF == OPERAND_CONSTANT_BUFFER && (token >> 20) & 3 == 2 && (token >> 22) & 7 == 0
}

fn selects(token: u32, component: u32) -> bool {
    match (token >> 2) & 3 {
        // Mask.
        0 => component < 4 && token & (1 << (4 + component)) != 0,
        // Swizzle.
        1 => (0..4).any(|lane| (token >> (4 + 2 * lane)) & 3 == component),
        // Select 1.
        2 => (token >> 4) & 3 == component,
        _ => false,
    }
}

fn program_chunk(dxbc: &[u8]) -> &[u8] {
    if dxbc.len() < 32 {
        return &[];
    }
    let i32_at = |at: usize| dxbc.get(at..at + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let count = i32_at(28).unwrap_or(0);
    let mut i = 0usize;
    while (i as i64) < i64::from(count) && 32 + 4 * i + 4 <= dxbc.len() {
        let offset = i32_at(32 + 4 * i).unwrap_or(-1);
        i += 1;
        let Ok(offset) = usize::try_from(offset) else { continue };
        if offset + 8 > dxbc.len() {
            continue;
        }
        let tag = &dxbc[offset..offset + 4];
        if tag == b"SHEX" || tag == b"SHDR" {
            let size = i32_at(offset + 4).unwrap_or(0);
            let size = usize::try_from(size).unwrap_or(0).min(dxbc.len() - offset - 8);
            return &dxbc[offset + 8..offset + 8 + size];
        }
    }
    &[]
}
