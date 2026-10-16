//! A baseline TIFF reader that keeps every sample (the `tiff` crate drops extra samples of an RGB image, and WIC
//! reads the first one as alpha). Strips or tiles, chunky or planar; uncompressed, LZW, Deflate or PackBits;
//! horizontal and floating-point predictors; 1/2/4/8/16-bit integers and 32-bit floats. The first image only.

/// The samples of an image, `samples_per_pixel` per pixel (chunky). Sub-byte depths are unpacked to one byte each
/// (not rescaled).
pub(crate) enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    F32(Vec<f32>),
}

pub(crate) struct TiffImage {
    pub width: usize,
    pub height: usize,
    pub samples_per_pixel: usize,
    pub bits: u16,
    pub photometric: u16,
    /// ExtraSamples: 0 unspecified, 1 associated alpha, 2 unassociated alpha.
    pub extra: Vec<u16>,
    pub colormap: Option<Vec<u16>>,
    pub samples: Samples,
}

struct Reader<'a> {
    b: &'a [u8],
    le: bool,
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> Result<u16, String> {
        let s = self.b.get(at..at + 2).ok_or("truncated")?;
        Ok(if self.le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) })
    }
    fn u32(&self, at: usize) -> Result<u32, String> {
        let s = self.b.get(at..at + 4).ok_or("truncated")?;
        let a = [s[0], s[1], s[2], s[3]];
        Ok(if self.le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
    }
}

fn type_size(t: u16) -> Option<usize> {
    Some(match t {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    })
}

/// Reads IFD 0's integer-valued tags.
fn tags(r: &Reader<'_>) -> Result<std::collections::HashMap<u16, Vec<u64>>, String> {
    let ifd = r.u32(4)? as usize;
    let n = usize::from(r.u16(ifd)?);
    let mut map = std::collections::HashMap::new();
    for i in 0..n {
        let e = ifd + 2 + 12 * i;
        let (tag, ty, count) = (r.u16(e)?, r.u16(e + 2)?, r.u32(e + 4)? as usize);
        let Some(size) = type_size(ty) else { continue };
        let at = if size * count <= 4 { e + 8 } else { r.u32(e + 8)? as usize };
        if count > r.b.len() {
            return Err("tag count runs past the file".into());
        }
        let mut v = Vec::with_capacity(count);
        for k in 0..count {
            v.push(match ty {
                1 | 6 | 7 => u64::from(*r.b.get(at + k).ok_or("truncated")?),
                3 | 8 => u64::from(r.u16(at + 2 * k)?),
                4 | 9 => u64::from(r.u32(at + 4 * k)?),
                _ => continue,
            });
        }
        map.insert(tag, v);
    }
    Ok(map)
}

fn packbits(input: &[u8], expected: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected);
    let mut i = 0;
    while i < input.len() && out.len() < expected {
        let n = input[i] as i8;
        i += 1;
        if n >= 0 {
            let len = n as usize + 1;
            out.extend_from_slice(&input[i..(i + len).min(input.len())]);
            i += len;
        } else if n != -128 {
            if let Some(&v) = input.get(i) {
                out.extend(std::iter::repeat_n(v, (1 - i32::from(n)) as usize));
            }
            i += 1;
        }
    }
    out
}

fn decompress(compression: u64, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = match compression {
        1 => input.to_vec(),
        5 => {
            let mut dec = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
            let mut out = vec![0u8; expected];
            let (mut at_in, mut at_out) = (0, 0);
            while at_out < expected {
                let r = dec.decode_bytes(&input[at_in..], &mut out[at_out..]);
                at_in += r.consumed_in;
                at_out += r.consumed_out;
                match r.status {
                    Ok(weezl::LzwStatus::Ok) if r.consumed_in + r.consumed_out > 0 => {}
                    _ => break,
                }
            }
            out.truncate(at_out);
            out
        }
        8 | 32946 => miniz_oxide::inflate::decompress_to_vec_zlib(input).map_err(|e| format!("deflate: {e:?}"))?,
        32773 => packbits(input, expected),
        other => return Err(format!("compression {other}")),
    };
    if out.len() < expected {
        return Err(format!("a chunk decoded to {} of {expected} bytes", out.len()));
    }
    out.truncate(expected);
    Ok(out)
}

/// Undoes the floating-point predictor (3) on one row of `count` 4-byte samples: byte differencing with a stride of
/// `stride` samples' worth of bytes, then the byte planes (most significant first) back into little-endian samples.
fn undo_float_predictor(row: &mut [u8], count: usize, stride: usize) {
    for i in stride..row.len() {
        row[i] = row[i].wrapping_add(row[i - stride]);
    }
    let tmp = row.to_vec();
    for i in 0..count {
        for b in 0..4 {
            row[4 * i + (3 - b)] = tmp[b * count + i];
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Decodes one chunk's rows (`width` pixels of `spp` samples each) into sample values, predictor undone.
fn chunk_samples(bytes: &[u8], rows: usize, width: usize, spp: usize, bits: u16, le: bool, predictor: u64, float: bool) -> Result<Samples, String> {
    let row_samples = width * spp;
    match bits {
        8 => {
            let mut v = bytes.to_vec();
            if predictor == 2 {
                for row in v.chunks_mut(row_samples) {
                    for i in spp..row.len() {
                        row[i] = row[i].wrapping_add(row[i - spp]);
                    }
                }
            }
            Ok(Samples::U8(v))
        }
        16 => {
            let mut v: Vec<u16> =
                bytes.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
            if predictor == 2 {
                for row in v.chunks_mut(row_samples) {
                    for i in spp..row.len() {
                        row[i] = row[i].wrapping_add(row[i - spp]);
                    }
                }
            }
            Ok(Samples::U16(v))
        }
        32 if float => {
            let mut b = bytes.to_vec();
            if predictor == 3 {
                for row in b.chunks_mut(4 * row_samples) {
                    undo_float_predictor(row, row_samples, spp);
                }
                return Ok(Samples::F32(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()));
            }
            Ok(Samples::F32(
                b.chunks_exact(4)
                    .map(|c| if le { f32::from_le_bytes([c[0], c[1], c[2], c[3]]) } else { f32::from_be_bytes([c[0], c[1], c[2], c[3]]) })
                    .collect(),
            ))
        }
        1 | 2 | 4 => {
            let row_bytes = (row_samples * usize::from(bits)).div_ceil(8);
            let mask = (1u16 << bits) - 1;
            let mut v = Vec::with_capacity(rows * row_samples);
            for row in bytes.chunks(row_bytes).take(rows) {
                for i in 0..row_samples {
                    let bit = i * usize::from(bits);
                    let byte = row.get(bit / 8).copied().unwrap_or(0);
                    v.push(((u16::from(byte) >> (8 - usize::from(bits) - bit % 8)) & mask) as u8);
                }
            }
            Ok(Samples::U8(v))
        }
        other => Err(format!("{other}-bit samples")),
    }
}

/// Reads the first image of a TIFF.
pub(crate) fn read(b: &[u8]) -> Result<TiffImage, String> {
    let le = match b.get(..4) {
        Some([b'I', b'I', 42, 0]) => true,
        Some([b'M', b'M', 0, 42]) => false,
        _ => return Err("not a classic TIFF".into()),
    };
    let r = Reader { b, le };
    let t = tags(&r)?;
    let one = |tag: u16, d: u64| t.get(&tag).and_then(|v| v.first().copied()).unwrap_or(d);
    let width = one(256, 0) as usize;
    let height = one(257, 0) as usize;
    let spp = one(277, 1) as usize;
    let bits = one(258, 1) as u16;
    if t.get(&258).is_some_and(|v| v.iter().any(|&x| x != u64::from(bits))) {
        return Err("mixed bit depths".into());
    }
    let compression = one(259, 1);
    let photometric = one(262, 1) as u16;
    let planar = one(284, 1) == 2;
    let predictor = one(317, 1);
    let float = one(339, 1) == 3;
    if width == 0 || height == 0 || spp == 0 || width.saturating_mul(height).saturating_mul(spp) > 1 << 30 {
        return Err("bad dimensions".into());
    }
    let (cw, ch, offsets, counts) = match (t.get(&324), t.get(&325)) {
        (Some(o), Some(c)) => (one(322, 0) as usize, one(323, 0) as usize, o.clone(), c.clone()),
        _ => (width, (one(278, height as u64) as usize).min(height).max(1), t.get(&273).cloned().unwrap_or_default(), t.get(&279).cloned().unwrap_or_default()),
    };
    if cw == 0 || ch == 0 {
        return Err("bad chunk size".into());
    }
    let (across, down) = (width.div_ceil(cw), height.div_ceil(ch));
    let planes = if planar { spp } else { 1 };
    let chunk_spp = if planar { 1 } else { spp };
    let row_bytes = (cw * chunk_spp * usize::from(bits)).div_ceil(8);
    let n = width * height * spp;
    let mut out = match (bits, float) {
        (32, true) => Samples::F32(vec![0.0; n]),
        (16, _) => Samples::U16(vec![0; n]),
        _ => Samples::U8(vec![0; n]),
    };
    for plane in 0..planes {
        for cy in 0..down {
            for cx in 0..across {
                let idx = plane * across * down + cy * across + cx;
                let (off, len) = (*offsets.get(idx).ok_or("missing chunk")? as usize, *counts.get(idx).ok_or("missing chunk")? as usize);
                let input = b.get(off..off.saturating_add(len).min(b.len())).ok_or("chunk past the end")?;
                // A strip at the bottom holds only the rows left; a tile is always whole.
                let rows = if t.contains_key(&324) { ch } else { ch.min(height - cy * ch) };
                let bytes = decompress(compression, input, rows * row_bytes)?;
                let samples = chunk_samples(&bytes, rows, cw, chunk_spp, bits, le, predictor, float)?;
                for y in 0..rows.min(height.saturating_sub(cy * ch)) {
                    for x in 0..cw.min(width.saturating_sub(cx * cw)) {
                        for s in 0..chunk_spp {
                            let from = (y * cw + x) * chunk_spp + s;
                            let to = ((cy * ch + y) * width + cx * cw + x) * spp + if planar { plane } else { s };
                            match (&mut out, &samples) {
                                (Samples::U8(o), Samples::U8(i)) => o[to] = i[from],
                                (Samples::U16(o), Samples::U16(i)) => o[to] = i[from],
                                (Samples::F32(o), Samples::F32(i)) => o[to] = i[from],
                                _ => return Err("sample type mismatch".into()),
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(TiffImage {
        width,
        height,
        samples_per_pixel: spp,
        bits,
        photometric,
        extra: t.get(&338).map(|v| v.iter().map(|&x| x as u16).collect()).unwrap_or_default(),
        colormap: t.get(&320).map(|v| v.iter().map(|&x| x as u16).collect()),
        samples: out,
    })
}
