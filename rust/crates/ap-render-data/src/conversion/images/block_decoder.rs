//! Reference CPU decoders for the v20 level formats (C# `BlockDecoder`, AP-DATA-81), for diagnostics and the image
//! preview: comparing converted levels texel-wise.

/// 8-bit texels of a level (`channels` per texel: 4 for RGBA, BC1, BC3 and BC7; 2 for R8G8 and BC5; 1 for R8 and
/// BC4), or `None` for formats not decoded here (float formats, BC6H) or data too short. BC7's 3-subset modes (0 and
/// 2) decode as magenta: the ISPC "fast" profiles APE uses never emit them.
pub fn decode(dxgi: u32, width: usize, height: usize, data: &[u8]) -> Option<Vec<u8>> {
    match dxgi {
        28 | 29 => return data.get(..width * height * 4).map(<[u8]>::to_vec),
        49 => return data.get(..width * height * 2).map(<[u8]>::to_vec),
        61 => return data.get(..width * height).map(<[u8]>::to_vec),
        _ => {}
    }
    let (bw, bh) = (width.div_ceil(4).max(1), height.div_ceil(4).max(1));
    let ch = match dxgi {
        71 | 72 | 77 | 78 | 98 | 99 => 4,
        80 => 1,
        83 => 2,
        _ => return None,
    };
    let block_bytes = if matches!(dxgi, 71 | 72 | 80) { 8 } else { 16 };
    let mut o = vec![0u8; width * height * ch];
    let mut blk = [0u8; 64];
    for by in 0..bh {
        for bx in 0..bw {
            let at = (by * bw + bx) * block_bytes;
            let src = data.get(at..at + block_bytes)?;
            match dxgi {
                71 | 72 => decode_bc1(src, &mut blk),
                77 | 78 => {
                    decode_bc1(&src[8..], &mut blk);
                    decode_alpha(&src[..8], &mut blk, 3, 4);
                }
                80 => decode_alpha(src, &mut blk, 0, 1),
                83 => {
                    decode_alpha(&src[..8], &mut blk, 0, 2);
                    decode_alpha(&src[8..], &mut blk, 1, 2);
                }
                _ => decode_bc7(src, &mut blk),
            }
            for y in 0..4 {
                for x in 0..4 {
                    let (px, py) = (bx * 4 + x, by * 4 + y);
                    if px >= width || py >= height {
                        continue;
                    }
                    for c in 0..ch {
                        o[(py * width + px) * ch + c] = blk[(y * 4 + x) * ch + c];
                    }
                }
            }
        }
    }
    Some(o)
}

fn decode_bc1(s: &[u8], o: &mut [u8; 64]) {
    let c0 = i32::from(s[0]) | (i32::from(s[1]) << 8);
    let c1 = i32::from(s[2]) | (i32::from(s[3]) << 8);
    let mut pal = [0i32; 16];
    let rgb = |pal: &mut [i32; 16], c: i32, i: usize| {
        pal[i * 4] = ((c >> 11) & 31) * 255 / 31;
        pal[i * 4 + 1] = ((c >> 5) & 63) * 255 / 63;
        pal[i * 4 + 2] = (c & 31) * 255 / 31;
        pal[i * 4 + 3] = 255;
    };
    rgb(&mut pal, c0, 0);
    rgb(&mut pal, c1, 1);
    for k in 0..3 {
        if c0 > c1 {
            pal[8 + k] = (2 * pal[k] + pal[4 + k]) / 3;
            pal[12 + k] = (pal[k] + 2 * pal[4 + k]) / 3;
        } else {
            pal[8 + k] = (pal[k] + pal[4 + k]) / 2;
            pal[12 + k] = 0;
        }
    }
    pal[11] = 255;
    pal[15] = if c0 > c1 { 255 } else { 0 };
    let idx = u32::from_le_bytes([s[4], s[5], s[6], s[7]]);
    for i in 0..16 {
        let k = ((idx >> (2 * i)) & 3) as usize;
        for c in 0..4 {
            o[i * 4 + c] = pal[k * 4 + c] as u8;
        }
    }
}

fn decode_alpha(s: &[u8], o: &mut [u8; 64], channel: usize, stride: usize) {
    let (a0, a1) = (i32::from(s[0]), i32::from(s[1]));
    let mut p = [a0, a1, 0, 0, 0, 0, 0, 0];
    if a0 > a1 {
        for k in 1..7 {
            p[k as usize + 1] = ((7 - k) * a0 + k * a1) / 7;
        }
    } else {
        for k in 1..5 {
            p[k as usize + 1] = ((5 - k) * a0 + k * a1) / 5;
        }
        p[6] = 0;
        p[7] = 255;
    }
    let bits = s[2..8].iter().enumerate().fold(0u64, |b, (i, &v)| b | (u64::from(v) << (8 * i)));
    for i in 0..16 {
        o[i * stride + channel] = p[((bits >> (3 * i)) & 7) as usize] as u8;
    }
}

const P2: [u16; 64] = [
    0xCCCC, 0x8888, 0xEEEE, 0xECC8, 0xC880, 0xFEEC, 0xFEC8, 0xEC80, 0xC800, 0xFFEC, 0xFE80, 0xE800, 0xFFE8, 0xFF00, 0xFFF0,
    0xF000, 0xF710, 0x008E, 0x7100, 0x08CE, 0x008C, 0x7310, 0x3100, 0x8CCE, 0x088C, 0x3110, 0x6666, 0x366C, 0x17E8, 0x0FF0,
    0x718E, 0x399C, 0xAAAA, 0xF0F0, 0x5A5A, 0x33CC, 0x3C3C, 0x55AA, 0x9696, 0xA55A, 0x73CE, 0x13C8, 0x324C, 0x3BDC, 0x6996,
    0xC33C, 0x9966, 0x0660, 0x0272, 0x04E4, 0x4E40, 0x2720, 0xC936, 0x936C, 0x39C6, 0x639C, 0x9336, 0x9CC6, 0x817E, 0xE718,
    0xCCF0, 0x0FCC, 0x7744, 0xEE22,
];

const ANCHOR2: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, 15, 15,
    6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];

const W2: [i32; 4] = [0, 21, 43, 64];
const W3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const W4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

struct Bits<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, n: i32) -> i32 {
        let mut v = 0;
        for i in 0..n {
            v |= i32::from((self.s[self.pos >> 3] >> (self.pos & 7)) & 1) << i;
            self.pos += 1;
        }
        v
    }
}

fn weight(bits: i32, i: i32) -> i32 {
    let i = i as usize;
    match bits {
        2 => W2[i & 3],
        3 => W3[i & 7],
        _ => W4[i & 15],
    }
}

#[allow(clippy::too_many_lines)] // one BC7 block, mode by mode
fn decode_bc7(s: &[u8], o: &mut [u8; 64]) {
    let mut mode = 0;
    while mode < 8 && (s[0] >> mode) & 1 == 0 {
        mode += 1;
    }
    if matches!(mode, 8 | 0 | 2) {
        for px in o.chunks_exact_mut(4) {
            px.copy_from_slice(&[255, 0, 255, 255]);
        }
        return;
    }
    // NS, PB, RB, ISB, CB, AB, EPB, SPB, IB, IB2
    let info: [i32; 10] = match mode {
        1 => [2, 6, 0, 0, 6, 0, 0, 1, 3, 0],
        3 => [2, 6, 0, 0, 7, 0, 1, 0, 2, 0],
        4 => [1, 0, 2, 1, 5, 6, 0, 0, 2, 3],
        5 => [1, 0, 2, 0, 7, 8, 0, 0, 2, 2],
        6 => [1, 0, 0, 0, 7, 7, 1, 0, 4, 0],
        _ => [2, 6, 0, 0, 5, 5, 1, 0, 2, 0],
    };
    let (ns, cb, ab, ib, ib2) = (info[0] as usize, info[4], info[5], info[8], info[9]);
    let mut r = Bits { s, pos: 0 };
    r.read(mode + 1);
    let part = r.read(info[1]) as usize;
    let rot = r.read(info[2]);
    let isb = r.read(info[3]);
    let mut ep = [0i32; 16]; // [subset][end][channel]
    for c in 0..3 {
        for k in 0..ns * 2 {
            ep[k * 4 + c] = r.read(cb);
        }
    }
    for k in 0..ns * 2 {
        ep[k * 4 + 3] = if ab > 0 { r.read(ab) } else { 255 };
    }
    let (mut cbits, mut abits) = (cb, ab);
    if info[6] != 0 {
        for k in 0..ns * 2 {
            let p = r.read(1);
            for c in 0..4 {
                if c < 3 || ab > 0 {
                    ep[k * 4 + c] = (ep[k * 4 + c] << 1) | p;
                }
            }
        }
        cbits += 1;
        if ab > 0 {
            abits += 1;
        }
    } else if info[7] != 0 {
        for sub in 0..ns {
            let p = r.read(1);
            for e in 0..2 {
                for c in 0..4 {
                    if c < 3 || ab > 0 {
                        ep[(sub * 2 + e) * 4 + c] = (ep[(sub * 2 + e) * 4 + c] << 1) | p;
                    }
                }
            }
        }
        cbits += 1;
        if ab > 0 {
            abits += 1;
        }
    }
    for k in 0..ns * 2 {
        for c in 0..4 {
            if c == 3 && ab == 0 {
                continue;
            }
            let n = if c < 3 { cbits } else { abits };
            let v = ep[k * 4 + c] << (8 - n);
            ep[k * 4 + c] = v | (v >> n);
        }
    }
    let subset = |i: usize| if ns == 2 { usize::from((P2[part] >> i) & 1 == 1) } else { 0 };
    let mut idx1 = [0i32; 16];
    let mut idx2 = [0i32; 16];
    for (i, v) in idx1.iter_mut().enumerate() {
        let anchor = i == 0 || (ns == 2 && subset(i) == 1 && i == usize::from(ANCHOR2[part]));
        *v = r.read(if anchor { ib - 1 } else { ib });
    }
    if ib2 > 0 {
        for (i, v) in idx2.iter_mut().enumerate() {
            *v = r.read(if i == 0 { ib2 - 1 } else { ib2 });
        }
    }
    for i in 0..16 {
        let sub = subset(i);
        let (mut ci, mut ai, mut cw, mut aw) = (idx1[i], idx1[i], ib, ib);
        if ib2 > 0 {
            if isb == 0 {
                ai = idx2[i];
                aw = ib2;
            } else {
                ci = idx2[i];
                cw = ib2;
                aw = ib;
            }
        }
        for c in 0..4 {
            let alpha = c == 3;
            let w = weight(if alpha { aw } else { cw }, if alpha { ai } else { ci });
            let (e0, e1) = (ep[(sub * 2) * 4 + c], ep[(sub * 2 + 1) * 4 + c]);
            o[i * 4 + c] = (((64 - w) * e0 + w * e1 + 32) >> 6) as u8;
        }
        match rot {
            1 => o.swap(i * 4 + 3, i * 4),
            2 => o.swap(i * 4 + 3, i * 4 + 1),
            3 => o.swap(i * 4 + 3, i * 4 + 2),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_81_reference_decoder() {
        assert_eq!(decode(29, 1, 1, &[1, 2, 3, 4]), Some(vec![1, 2, 3, 4]));
        assert_eq!(decode(95, 4, 4, &[0; 16]), None);
        // BC1: c0 = white, c1 = black, all index 0.
        let bc1 = decode(71, 4, 4, &[0xFF, 0xFF, 0, 0, 0, 0, 0, 0]).unwrap_or_default();
        assert!(bc1.chunks_exact(4).all(|p| p == [255, 255, 255, 255]));
        // BC4 ramp endpoints, every index 1 → a1.
        let bc4 = decode(80, 4, 4, &[200, 100, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24]).unwrap_or_default();
        assert!(bc4.iter().all(|&v| v == 100));
        // A BC7 mode-0 block is magenta.
        let bc7 = decode(98, 4, 4, &[1; 16]).unwrap_or_default();
        assert_eq!(&bc7[..4], &[255, 0, 255, 255]);
        assert_eq!(decode(71, 8, 8, &[0; 8]), None);
    }
}
