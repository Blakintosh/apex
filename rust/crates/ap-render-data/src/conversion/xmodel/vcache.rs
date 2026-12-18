//! APE's triangle-order optimiser (C# `VertexCacheOptimizer`; 0x14021E2F0, called by the xmesh converter with weights
//! {1.0, 0.5, 1.3} and a 256-triangle interleave): a greedy fan builder over a 14-entry FIFO vertex cache, then an
//! interleave of 256-triangle blocks from the two halves of the list (AP-DATA-61).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::io::{DataError, DataResult};

const CACHE_SIZE: usize = 14;
const W_MISS: f32 = 1.0;
const W_VALENCE: f32 = 0.5;
const W_POSITION: f32 = 1.3;
const BLOCK: usize = 256;

/// Per-triangle liveness and per-vertex live triangle counts while emitting.
struct FanState {
    live: Vec<bool>,
    count: Vec<i32>,
    /// Min-queue on (count, vertex); stale entries are skipped (counts only go down).
    fallback: BinaryHeap<Reverse<u64>>,
    active: usize,
    list: Vec<usize>,
}

fn key(count: i32, vertex: usize) -> u64 {
    (u64::from(count as u32) << 32) | vertex as u64
}

/// Reorders `indices` (3 per triangle).
pub(crate) fn optimize(indices: &[u32]) -> DataResult<Vec<u32>> {
    let tri_count = indices.len() / 3;
    let n3 = 3 * tri_count;
    let mut output = vec![u32::MAX; n3];
    let max_index = indices.iter().copied().max().unwrap_or(0) as usize;
    let mut offsets = vec![0usize; max_index + 2];

    // Vertex -> triangle adjacency (0x14021EC70), degenerate repeats dropped.
    let (adj, clean) = build_adjacency(indices, tri_count, &mut offsets);
    let vertex_count = offsets.len() - 1;
    let mut fan = FanState {
        live: vec![true; tri_count],
        count: vec![0; vertex_count],
        fallback: BinaryHeap::new(),
        active: 0,
        list: Vec::new(),
    };
    let mut max_fan = 0;
    for v in 0..vertex_count {
        let c = offsets[v + 1] - offsets[v];
        fan.count[v] = c as i32;
        max_fan = max_fan.max(c);
        if c > 0 {
            fan.active += 1;
            fan.fallback.push(Reverse(key(c as i32, v)));
        }
    }
    fan.list = vec![0; max_fan];

    // The FIFO window: the exe keeps it in a 1000-int scratch buffer, valid entries [start, end] inclusive. Pushes
    // only write past the end before reading, so stale entries beyond the window never matter.
    let mut buf = vec![-1i64; 1000.max(CACHE_SIZE + 3 * max_fan + 8)];
    let mut out_pos = 0;
    while fan.active > 0 {
        let mut best_score = f32::MAX;
        let mut best: Option<usize> = None;
        // Score every vertex in the window (0x14021F1A0).
        for w in 0..CACHE_SIZE {
            let Ok(v) = usize::try_from(buf[w]) else { continue };
            let live_count = fan.count[v];
            if live_count == 0 {
                continue;
            }
            let (mut sim_start, mut sim_end) = (0, CACHE_SIZE - 1);
            let misses = emit_fan(&mut buf, &mut sim_start, &mut sim_end, &mut fan, &adj, offsets[v], offsets[v + 1], indices, &clean, None, &mut out_pos);
            let pos = buf[sim_start..=sim_end].iter().position(|&x| x == v as i64).unwrap_or(sim_end - sim_start + 1);
            let score = misses as f32 * W_MISS - live_count as f32 * W_VALENCE + (pos as f32 * W_POSITION) / 14.0;
            if best_score > score {
                best = Some(v);
                best_score = score;
            }
        }
        let best = match best {
            Some(b) => b,
            None => loop {
                let Some(&Reverse(k)) = fan.fallback.peek() else {
                    return Err(DataError::Invalid("vertex cache optimiser ran out of triangles".into()));
                };
                let v = (k & 0xffff_ffff) as usize;
                if k == key(fan.count[v], v) {
                    break v;
                }
                fan.fallback.pop();
            },
        };
        let (mut start, mut end) = (0, CACHE_SIZE - 1);
        emit_fan(&mut buf, &mut start, &mut end, &mut fan, &adj, offsets[best], offsets[best + 1], indices, &clean, Some(&mut output), &mut out_pos);
        // Compact the window back to the front of the buffer.
        buf.copy_within(start..start + CACHE_SIZE, 0);
    }

    // Interleave 256-triangle blocks from the two halves.
    let blocks = tri_count / BLOCK + usize::from(!tri_count.is_multiple_of(BLOCK));
    let (mut ra, mut rb) = (0, 3 * BLOCK * (blocks >> 1));
    if blocks & 1 != 0 {
        ra = 3 * BLOCK * (blocks >> 1);
        rb = 0;
    }
    let chunk = 3 * BLOCK;
    let mut result = Vec::with_capacity(n3);
    let overrun = || DataError::Invalid("vertex cache interleave ran past the index list".into());
    while result.len() < n3 {
        let c1 = chunk.min(n3 - result.len());
        result.extend_from_slice(output.get(ra..ra + c1).ok_or_else(overrun)?);
        ra += c1;
        let c2 = chunk.min(n3 - result.len());
        if c2 == 0 {
            break;
        }
        result.extend_from_slice(output.get(rb..rb + c2).ok_or_else(overrun)?);
        rb += c2;
    }
    Ok(result)
}

/// Returns (adjacency, the index list with each triangle's repeated vertices replaced by -1).
fn build_adjacency(idx: &[u32], tri_count: usize, offsets: &mut [usize]) -> (Vec<usize>, Vec<i64>) {
    let n3 = 3 * tri_count;
    let mut clean = vec![0i64; n3];
    for t in 0..tri_count {
        let a = i64::from(idx[3 * t]);
        let mut b = i64::from(idx[3 * t + 1]);
        let mut c = i64::from(idx[3 * t + 2]);
        if b == a {
            b = -1;
        }
        if c == a || c == b {
            c = -1;
        }
        clean[3 * t] = a;
        clean[3 * t + 1] = b;
        clean[3 * t + 2] = c;
    }
    for &v in &clean {
        if v >= 0 {
            offsets[v as usize + 1] += 1;
        }
    }
    for i in 1..offsets.len() {
        offsets[i] += offsets[i - 1];
    }
    // Each vertex's triangles in index-list order (the exe scans for the next free slot).
    let mut fill = offsets[..offsets.len() - 1].to_vec();
    let mut adj = vec![0usize; n3];
    for (i, &v) in clean.iter().enumerate() {
        if v >= 0 {
            adj[fill[v as usize]] = i / 3;
            fill[v as usize] += 1;
        }
    }
    (adj, clean)
}

/// Emits (or, without `output`, simulates) all live triangles of one vertex (0x14021EF40): repeatedly the triangle
/// with the fewest cache misses (first in the swap-removed list on ties), pushing missing vertices into the FIFO.
/// Returns the total misses.
#[allow(clippy::too_many_arguments)]
fn emit_fan(
    buf: &mut [i64],
    start: &mut usize,
    end: &mut usize,
    fan: &mut FanState,
    adj: &[usize],
    s: usize,
    e: usize,
    idx: &[u32],
    clean: &[i64],
    mut output: Option<&mut Vec<u32>>,
    out_pos: &mut usize,
) -> usize {
    let mut n = 0;
    for &t in &adj[s..e] {
        if fan.live[t] {
            fan.list[n] = t;
            n += 1;
        }
    }
    let mut total = 0;
    while n > 0 {
        let (mut best_tri, mut at, mut best_miss) = (0, 0, u32::MAX);
        for (i, &t) in fan.list[..n].iter().enumerate() {
            let miss = misses(&buf[*start..=*end], [idx[3 * t], idx[3 * t + 1], idx[3 * t + 2]]);
            if miss < best_miss {
                best_tri = t;
                at = i;
                best_miss = miss;
            }
        }
        let tri = [idx[3 * best_tri], idx[3 * best_tri + 1], idx[3 * best_tri + 2]];
        total += push(buf, start, end, tri);
        if let Some(out) = output.as_deref_mut() {
            fan.live[best_tri] = false;
            out[*out_pos..*out_pos + 3].copy_from_slice(&tri);
            *out_pos += 3;
            for &v in &clean[3 * best_tri..3 * best_tri + 3] {
                if v >= 0 {
                    retire(fan, v as usize);
                }
            }
        }
        n -= 1;
        fan.list[at] = fan.list[n];
    }
    total
}

fn found(window: &[i64], tri: [u32; 3]) -> [bool; 3] {
    let mut f = [false; 3];
    for &x in window {
        for k in 0..3 {
            if x == i64::from(tri[k]) {
                f[k] = true;
            }
        }
    }
    f
}

fn misses(window: &[i64], tri: [u32; 3]) -> u32 {
    found(window, tri).iter().map(|&f| u32::from(!f)).sum()
}

fn retire(fan: &mut FanState, v: usize) {
    fan.count[v] -= 1;
    let c = fan.count[v];
    if c == 0 {
        fan.active -= 1;
    } else {
        fan.fallback.push(Reverse(key(c, v)));
    }
}

/// FIFO push of a triangle's missing vertices (0x14021EE00): the window slides by one per miss.
fn push(buf: &mut [i64], start: &mut usize, end: &mut usize, tri: [u32; 3]) -> usize {
    let f = found(&buf[*start..=*end], tri);
    let mut added = 0;
    for k in 0..3 {
        if !f[k] {
            *start += 1;
            *end += 1;
            buf[*end] = i64::from(tri[k]);
            added += 1;
        }
    }
    added
}
