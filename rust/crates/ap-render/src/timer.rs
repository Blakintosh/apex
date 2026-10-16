//! GPU time of a span of work (C# `GpuFrameTimer`): timestamp queries in a small ring, read back without stalling
//! (`DONOTFLUSH`); the result is NaN until the first arrives.

use anyhow::{Context as _, Result};
use windows::Win32::Graphics::Direct3D11::*;

struct QuerySet {
    disjoint: ID3D11Query,
    begin: ID3D11Query,
    end: ID3D11Query,
    pending: bool,
}

pub struct GpuTimer {
    sets: Vec<QuerySet>,
    next: usize,
    open: Option<usize>,
    /// GPU milliseconds of the newest span whose result arrived.
    pub last_ms: f64,
}

fn query(device: &ID3D11Device, kind: D3D11_QUERY) -> Result<ID3D11Query> {
    let mut q = None;
    // SAFETY: a valid descriptor.
    unsafe { device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut q)) }?;
    q.context("no query")
}

impl GpuTimer {
    pub fn new(device: &ID3D11Device, depth: usize) -> Result<GpuTimer> {
        let mut sets = Vec::new();
        for _ in 0..depth {
            sets.push(QuerySet {
                disjoint: query(device, D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                begin: query(device, D3D11_QUERY_TIMESTAMP)?,
                end: query(device, D3D11_QUERY_TIMESTAMP)?,
                pending: false,
            });
        }
        Ok(GpuTimer { sets, next: 0, open: None, last_ms: f64::NAN })
    }

    pub fn has_pending(&self) -> bool {
        self.sets.iter().any(|s| s.pending)
    }

    pub fn begin(&mut self, ctx: &ID3D11DeviceContext) {
        self.poll(ctx);
        let i = self.next;
        if self.sets[i].pending {
            // The ring is full: skip timing this frame rather than stall.
            self.open = None;
            return;
        }
        self.next = (self.next + 1) % self.sets.len();
        // SAFETY: live queries of this device.
        unsafe {
            ctx.Begin(&self.sets[i].disjoint);
            ctx.End(&self.sets[i].begin);
        }
        self.open = Some(i);
    }

    pub fn end(&mut self, ctx: &ID3D11DeviceContext) {
        let Some(i) = self.open.take() else { return };
        // SAFETY: live queries of this device.
        unsafe {
            ctx.End(&self.sets[i].end);
            ctx.End(&self.sets[i].disjoint);
        }
        self.sets[i].pending = true;
    }

    /// Collects every finished result (oldest first); true when `last_ms` changed.
    pub fn poll(&mut self, ctx: &ID3D11DeviceContext) -> bool {
        let mut changed = false;
        let n = self.sets.len();
        for k in 0..n {
            let set = &mut self.sets[(self.next + k) % n];
            if !set.pending {
                continue;
            }
            let mut disjoint = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
            let (mut t0, mut t1) = (0u64, 0u64);
            let flag = D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32;
            // Through the vtable: the wrapper folds S_FALSE ("not ready") into Ok. S_OK (0) means the data is there.
            let get = |q: &ID3D11Query, out: *mut std::ffi::c_void, size: u32| -> bool {
                use windows::core::Interface;
                // SAFETY: `out` has room for `size` bytes, what this query writes.
                unsafe { (Interface::vtable(ctx).GetData)(ctx.as_raw(), q.as_raw(), out, size, flag).0 == 0 }
            };
            let ready = get(&set.disjoint, std::ptr::from_mut(&mut disjoint).cast(), size_of::<D3D11_QUERY_DATA_TIMESTAMP_DISJOINT>() as u32)
                && get(&set.begin, std::ptr::from_mut(&mut t0).cast(), 8)
                && get(&set.end, std::ptr::from_mut(&mut t1).cast(), 8);
            // GetData returns S_FALSE (Ok) while not ready; a zero frequency means no data yet.
            if !ready || disjoint.Frequency == 0 {
                continue;
            }
            set.pending = false;
            if !disjoint.Disjoint.as_bool() && t1 >= t0 {
                self.last_ms = (t1 - t0) as f64 * 1000.0 / disjoint.Frequency as f64;
                changed = true;
            }
        }
        changed
    }
}
