//! The BC4/BC5 ("DXT5 alpha") block encoder statically linked into APE (C# `Ldxt`; 0x140717790 / 0x1407179A0, its
//! SSE2/SSE4.1 paths 0x140738AF0/0x140738A40 and 0x140737350/0x140736F70 give identical results; AP-DATA-80).
//! Refinement is off (APE passes 0).

/// A BC4 block from 16 bytes (row-major 4x4).
pub(crate) fn encode_bc4(px: &[u8; 16], dst: &mut [u8]) {
    let (a0, a1) = choose_endpoints(px);
    dst[0] = a0;
    dst[1] = a1;
    write_indices(&mut dst[2..8], indices(a0, a1, px));
}

/// A BC5 block from R and G. Faithful to the library: the endpoints come from R and G but the **indices of both
/// halves are computed against lane 3, which is all zero**.
pub(crate) fn encode_bc5(r: &[u8; 16], g: &[u8; 16], dst: &mut [u8]) {
    let zero = [0u8; 16];
    let (r0, r1) = choose_endpoints(r);
    dst[0] = r0;
    dst[1] = r1;
    write_indices(&mut dst[2..8], indices(r0, r1, &zero));
    let (g0, g1) = choose_endpoints(g);
    dst[8] = g0;
    dst[9] = g1;
    write_indices(&mut dst[10..16], indices(g0, g1, &zero));
}

fn write_indices(dst: &mut [u8], idx: u64) {
    for (i, d) in dst.iter_mut().enumerate().take(6) {
        *d = (idx >> (8 * i)) as u8;
    }
}

/// 0x140717790 head + 0x140738AF0.
fn choose_endpoints(px: &[u8; 16]) -> (u8, u8) {
    let (mut min, mut max, mut min_nz, mut max255) = (255i32, 0i32, 255i32, 0i32);
    for &b in px {
        let v = i32::from(b);
        min = min.min(v);
        max = max.max(v);
        min_nz = min_nz.min(if v == 0 { 255 } else { v });
        max255 = max255.max(if v == 255 { 0 } else { v });
    }
    if (max - min) as u32 >= 8 {
        let err = error(max, min, px);
        if err != 0 && min_nz < max255 && error(min_nz, max255, px) < err {
            return (min_nz as u8, max255 as u8);
        }
        (max as u8, min as u8)
    } else {
        (max as u8, min as u8)
    }
}

fn palette(a0: i32, a1: i32) -> [i32; 8] {
    if a0 <= a1 {
        [a0, a1, (a1 + 4 * a0) / 5, (3 * a0 + 2 * a1) / 5, (3 * a1 + 2 * a0) / 5, (a0 + 4 * a1) / 5, 0, 255]
    } else {
        [
            a0,
            a1,
            (a1 + 6 * a0) / 7,
            (5 * a0 + 2 * a1) / 7,
            (3 * a1 + 4 * a0) / 7,
            (3 * a0 + 4 * a1) / 7,
            (5 * a1 + 2 * a0) / 7,
            (a0 + 6 * a1) / 7,
        ]
    }
}

/// 0x140737350: the block's summed squared distance to the nearest palette entry.
fn error(a0: i32, a1: i32, px: &[u8; 16]) -> u32 {
    let p = palette(a0, a1);
    px.iter()
        .map(|&v| p.iter().map(|&e| (i32::from(v) - e) * (i32::from(v) - e)).min().unwrap_or(0) as u32)
        .fold(0u32, u32::wrapping_add)
}

/// 0x140719230: a 3-bit index per texel; the first strictly smaller squared error wins (order a0, a1, p2..p7).
fn indices(a0: u8, a1: u8, px: &[u8; 16]) -> u64 {
    let p = palette(i32::from(a0), i32::from(a1));
    let mut bits = 0u64;
    for (i, &v) in px.iter().enumerate() {
        let v = i32::from(v);
        let mut best = 0;
        let mut best_err = (p[0] - v) * (p[0] - v);
        for (k, &e) in p.iter().enumerate().skip(1) {
            let d = (e - v) * (e - v);
            if d < best_err {
                best = k;
                best_err = d;
            }
        }
        bits |= (best as u64) << (3 * i);
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_80_bc4_flat_and_ramp() {
        let mut out = [0u8; 8];
        encode_bc4(&[7; 16], &mut out);
        assert_eq!(out, [7, 7, 0, 0, 0, 0, 0, 0]);
        let ramp: [u8; 16] = std::array::from_fn(|i| (i * 17) as u8);
        encode_bc4(&ramp, &mut out);
        assert_eq!((out[0], out[1]), (255, 0));
    }

    #[test]
    fn ap_data_80_bc5_indices_come_from_the_zero_lane() {
        let r: [u8; 16] = std::array::from_fn(|i| (i * 16) as u8);
        let mut out = [0u8; 16];
        encode_bc5(&r, &r, &mut out);
        // Every index points at the endpoint nearest 0, whatever the texel.
        let idx = u64::from_le_bytes([out[2], out[3], out[4], out[5], out[6], out[7], 0, 0]);
        let first = idx & 7;
        assert!((0..16).all(|i| (idx >> (3 * i)) & 7 == first));
    }
}
