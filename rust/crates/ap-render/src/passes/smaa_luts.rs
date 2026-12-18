//! SMAA's precomputed lookup textures, generated rather than shipped (C# `SmaaLookupTextures`): a port of the
//! reference generators from SMAA (Jorge Jimenez et al., MIT licence, github.com/iryoku/smaa, Scripts/AreaTex.py and
//! Scripts/SearchTex.py). ToolsGfx embeds the same tables (areaTex 160×560 R8G8, searchTex 66×33 R8); the outputs
//! matched the captured textures byte for byte. ToolsGfx's revision is older than today's headers: searchTex is the
//! uncropped 66×33 table of raw deltas 0/1/2, and the orthogonal U patterns (3 and 12) are the plain sum of their
//! halves, without the later `smootharea` step.

use std::collections::HashMap;
use std::sync::OnceLock;

pub const AREA_WIDTH: u32 = 160;
pub const AREA_HEIGHT: u32 = 560;
pub const SEARCH_WIDTH: u32 = 66;
pub const SEARCH_HEIGHT: u32 = 33;

const SIZE_ORTHO: i32 = 16;
const SIZE_DIAG: i32 = 20;
const SAMPLES_DIAG: i32 = 30;

const OFFSETS_ORTHO: [f64; 7] = [0.0, -0.25, 0.25, -0.125, 0.125, -0.375, 0.375];
const OFFSETS_DIAG: [(f64, f64); 5] = [(0.0, 0.0), (0.25, -0.25), (-0.25, 0.25), (0.125, -0.125), (-0.125, 0.125)];
const EDGES_ORTHO: [(i32, i32); 16] =
    [(0, 0), (3, 0), (0, 3), (3, 3), (1, 0), (4, 0), (1, 3), (4, 3), (0, 1), (3, 1), (0, 4), (3, 4), (1, 1), (4, 1), (1, 4), (4, 4)];
const EDGES_DIAG: [(i32, i32); 16] =
    [(0, 0), (1, 0), (0, 2), (1, 2), (2, 0), (3, 0), (2, 2), (3, 2), (0, 1), (1, 1), (0, 3), (1, 3), (2, 1), (3, 1), (2, 3), (3, 3)];

type A = (f64, f64);

/// areaTex: 160×560 R8G8, rows of 320 bytes. Computed once per process.
pub fn area() -> &'static [u8] {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    T.get_or_init(generate_area)
}

/// searchTex: 66×33 R8. Computed once per process.
pub fn search() -> &'static [u8] {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    T.get_or_init(generate_search)
}

fn put(tex: &mut [u8], x: i32, y: i32, a: A) {
    let i = ((y * AREA_WIDTH as i32 + x) * 2) as usize;
    // Python int(): truncation.
    tex[i] = (255.0 * a.0) as i32 as u8;
    tex[i + 1] = (255.0 * a.1) as i32 as u8;
}

pub fn generate_area() -> Vec<u8> {
    use rayon::prelude::*;
    let mut tex = vec![0u8; (AREA_WIDTH * AREA_HEIGHT * 2) as usize];
    // Every slice fills its own texels: compute in parallel, write in order.
    let slices: Vec<Vec<(i32, i32, A)>> = (0..OFFSETS_ORTHO.len() + OFFSETS_DIAG.len())
        .into_par_iter()
        .map(|s| if s < OFFSETS_ORTHO.len() { ortho_slice(s) } else { diag_slice(s - OFFSETS_ORTHO.len()) })
        .collect();
    for slice in slices {
        for (x, y, a) in slice {
            put(&mut tex, x, y, a);
        }
    }
    tex
}

fn ortho_slice(slice: usize) -> Vec<(i32, i32, A)> {
    let offset = OFFSETS_ORTHO[slice];
    let base_y = 5 * SIZE_ORTHO * slice as i32;
    let mut out = Vec::new();
    for (pattern, e) in EDGES_ORTHO.iter().enumerate() {
        for left in 0..SIZE_ORTHO {
            for right in 0..SIZE_ORTHO {
                // Distances are stored quadratically compressed.
                let a = area_ortho(pattern, left * left, right * right, offset);
                out.push((SIZE_ORTHO * e.0 + left, base_y + SIZE_ORTHO * e.1 + right, a));
            }
        }
    }
    out
}

fn diag_slice(slice: usize) -> Vec<(i32, i32, A)> {
    let offset = OFFSETS_DIAG[slice];
    let (base_x, base_y) = (5 * SIZE_ORTHO, 4 * SIZE_DIAG * slice as i32);
    let mut out = Vec::new();
    for (pattern, e) in EDGES_DIAG.iter().enumerate() {
        for left in 0..SIZE_DIAG {
            for right in 0..SIZE_DIAG {
                let a = area_diag(pattern, left, right, offset);
                out.push((base_x + SIZE_DIAG * e.0 + left, base_y + SIZE_DIAG * e.1 + right, a));
            }
        }
    }
    out
}

pub fn generate_search() -> Vec<u8> {
    let bilinear = |e0: f64, e1: f64, e2: f64, e3: f64| {
        let lerp = |a: f64, b: f64, p: f64| a + (b - a) * p;
        let a = lerp(e0, e1, 1.0 - 0.25);
        let b = lerp(e2, e3, 1.0 - 0.25);
        lerp(a, b, 1.0 - 0.125)
    };
    // Reverse lookup of the bilinear fetch at (−0.25, −0.125) over the four edge bits.
    let mut edge: HashMap<u64, [i32; 4]> = HashMap::new();
    for a in 0..=1 {
        for b in 0..=1 {
            for c in 0..=1 {
                for d in 0..=1 {
                    edge.insert(bilinear(f64::from(a), f64::from(b), f64::from(c), f64::from(d)).to_bits(), [a, b, c, d]);
                }
            }
        }
    }
    let delta_left = |left: &[i32; 4], top: &[i32; 4]| {
        let mut d = 0;
        if top[3] == 1 {
            d += 1;
        }
        if d == 1 && top[2] == 1 && left[1] != 1 && left[3] != 1 {
            d += 1;
        }
        d
    };
    let delta_right = |left: &[i32; 4], top: &[i32; 4]| {
        let mut d = 0;
        if top[3] == 1 && left[1] != 1 && left[3] != 1 {
            d += 1;
        }
        if d == 1 && top[2] == 1 && left[0] != 1 && left[2] != 1 {
            d += 1;
        }
        d
    };
    let mut tex = vec![0u8; (SEARCH_WIDTH * SEARCH_HEIGHT) as usize];
    for x in 0..33usize {
        for y in 0..33usize {
            let (Some(left), Some(top)) = (edge.get(&(0.03125 * x as f64).to_bits()), edge.get(&(0.03125 * y as f64).to_bits())) else { continue };
            tex[y * SEARCH_WIDTH as usize + x] = delta_left(left, top) as u8;
            tex[y * SEARCH_WIDTH as usize + 33 + x] = delta_right(left, top) as u8;
        }
    }
    tex
}

/// The area under the line p1→p2 for the pixel x..x+1.
fn area_line(p1x: f64, p1y: f64, p2x: f64, p2y: f64, x: i32) -> A {
    let (dx, dy) = (p2x - p1x, p2y - p1y);
    let x1 = f64::from(x);
    let x2 = x1 + 1.0;
    let y1 = p1y + dy * (x1 - p1x) / dx;
    let y2 = p1y + dy * (x2 - p1x) / dx;
    let inside = (x1 >= p1x && x1 < p2x) || (x2 > p1x && x2 <= p2x);
    if !inside {
        return (0.0, 0.0);
    }
    let trapezoid = 1f64.copysign(y1) == 1f64.copysign(y2) || y1.abs() < 1e-4 || y2.abs() < 1e-4;
    if trapezoid {
        let a = (y1 + y2) / 2.0;
        return if a < 0.0 { (a.abs(), 0.0) } else { (0.0, a.abs()) };
    }
    // Two triangles.
    let xc = -p1y * dx / dy + p1x;
    let frac = xc - xc.trunc();
    let a1 = if xc > p1x { y1 * frac / 2.0 } else { 0.0 };
    let a2 = if xc < p2x { y2 * (1.0 - frac) / 2.0 } else { 0.0 };
    let aa = if a1.abs() > a2.abs() { a1 } else { -a2 };
    if aa < 0.0 { (a1.abs(), a2.abs()) } else { (a2.abs(), a1.abs()) }
}

fn avg(a: A, b: A) -> A {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

fn add(a: A, b: A) -> A {
    (a.0 + b.0, a.1 + b.1)
}

fn area_ortho(pattern: usize, left: i32, right: i32, offset: f64) -> A {
    let d = f64::from(left + right + 1);
    let o1 = 0.5 + offset;
    let o2 = 0.5 + offset - 1.0;
    let h = d / 2.0;
    match pattern {
        1 if left <= right => area_line(0.0, o2, h, 0.0, left),
        2 if left >= right => area_line(h, 0.0, d, o2, left),
        3 => add(area_line(0.0, o2, h, 0.0, left), area_line(h, 0.0, d, o2, left)),
        4 if left <= right => area_line(0.0, o1, h, 0.0, left),
        6 if offset.abs() > 0.0 => {
            avg(area_line(0.0, o1, d, o2, left), add(area_line(0.0, o1, h, 0.0, left), area_line(h, 0.0, d, o2, left)))
        }
        6 | 7 | 14 => area_line(0.0, o1, d, o2, left),
        8 if left >= right => area_line(h, 0.0, d, o1, left),
        9 if offset.abs() > 0.0 => {
            avg(area_line(0.0, o2, d, o1, left), add(area_line(0.0, o2, h, 0.0, left), area_line(h, 0.0, d, o1, left)))
        }
        9 | 11 | 13 => area_line(0.0, o2, d, o1, left),
        12 => add(area_line(0.0, o1, h, 0.0, left), area_line(h, 0.0, d, o1, left)),
        _ => (0.0, 0.0),
    }
}

/// The fraction of the SAMPLES_DIAG² samples of pixel (px, py) on the positive side of p1→p2.
fn area1(p1: (f64, f64), p2: (f64, f64), px: f64, py: f64) -> f64 {
    if p1 == p2 {
        return 1.0;
    }
    let (xm, ym) = ((p1.0 + p2.0) / 2.0, (p1.1 + p2.1) / 2.0);
    let (a, b) = (p2.1 - p1.1, p1.0 - p2.0);
    let mut count = 0;
    for x in 0..SAMPLES_DIAG {
        for y in 0..SAMPLES_DIAG {
            let sx = px + f64::from(x) / f64::from(SAMPLES_DIAG - 1);
            let sy = py + f64::from(y) / f64::from(SAMPLES_DIAG - 1);
            if a * (sx - xm) + b * (sy - ym) > 0.0 {
                count += 1;
            }
        }
    }
    f64::from(count) / f64::from(SAMPLES_DIAG * SAMPLES_DIAG)
}

fn area_diag_line(pattern: usize, mut p1: (f64, f64), mut p2: (f64, f64), left: i32, offset: (f64, f64)) -> A {
    let e = EDGES_DIAG[pattern];
    if e.0 > 0 {
        p1 = (p1.0 + offset.0, p1.1 + offset.1);
    }
    if e.1 > 0 {
        p2 = (p2.0 + offset.0, p2.1 + offset.1);
    }
    let l = f64::from(left);
    let a1 = area1(p1, p2, 1.0 + l, l);
    let a2 = area1(p1, p2, 1.0 + l, 1.0 + l);
    (1.0 - a1, a2)
}

fn area_diag(pattern: usize, left: i32, right: i32, offset: (f64, f64)) -> A {
    let d = f64::from(left + right + 1);
    let a = |ax: f64, ay: f64, bx: f64, by: f64| area_diag_line(pattern, (ax, ay), (bx + d, by + d), left, offset);
    match pattern {
        0 => avg(a(1.0, 1.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 0.0)),
        1 => avg(a(1.0, 0.0, 0.0, 0.0), a(1.0, 0.0, 1.0, 0.0)),
        2 => avg(a(0.0, 0.0, 1.0, 0.0), a(1.0, 0.0, 1.0, 0.0)),
        3 => a(1.0, 0.0, 1.0, 0.0),
        4 => avg(a(1.0, 1.0, 0.0, 0.0), a(1.0, 1.0, 1.0, 0.0)),
        5 => avg(a(1.0, 1.0, 0.0, 0.0), a(1.0, 0.0, 1.0, 0.0)),
        6 => a(1.0, 1.0, 1.0, 0.0),
        7 => avg(a(1.0, 1.0, 1.0, 0.0), a(1.0, 0.0, 1.0, 0.0)),
        8 => avg(a(0.0, 0.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 1.0)),
        9 => a(1.0, 0.0, 1.0, 1.0),
        10 => avg(a(0.0, 0.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 0.0)),
        11 => avg(a(1.0, 0.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 0.0)),
        12 => a(1.0, 1.0, 1.0, 1.0),
        13 => avg(a(1.0, 1.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 1.0)),
        14 => avg(a(1.0, 1.0, 1.0, 1.0), a(1.0, 1.0, 1.0, 0.0)),
        _ => avg(a(1.0, 1.0, 1.0, 1.0), a(1.0, 0.0, 1.0, 0.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_rnd_17_smaa_tables_have_the_captured_sizes_and_raw_deltas() {
        assert_eq!(area().len(), (AREA_WIDTH * AREA_HEIGHT * 2) as usize);
        let s = search();
        assert_eq!(s.len(), (SEARCH_WIDTH * SEARCH_HEIGHT) as usize);
        assert!(s.iter().all(|&v| v <= 2));
        assert!(s.contains(&2));
        // Pattern 0 (no edges) has no area.
        assert_eq!(&area()[..2], &[0, 0]);
    }
}
