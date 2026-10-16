//! Binding constant buffers, SRVs, UAVs and samplers to a pipeline purely by reflected name, as ToolsGfx does (C#
//! `ShaderBindings`): each name is looked up in every stage's reflection and bound to whatever register that variant's
//! compiler gave it. Setting a name no stage declares is a no-op (`try_*`), so engine code offers every code resource
//! and each variant takes what it reads.
//!
//! Names resolve to registers once, at construction. `apply` writes every declared register (null where nothing is
//! assigned, so a missing image reads zeros whatever was bound before), one call per contiguous run of a stage's
//! table.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use anyhow::{Result, anyhow, bail};
use ap_render_data::shaders::ShaderInputType;
use windows::Win32::Graphics::Direct3D11::*;

use super::program::{ShaderObject, ShaderProgram, Stage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Table {
    Cbv,
    Srv,
    Uav,
    Sampler,
}

fn table_of(kind: ShaderInputType) -> Table {
    match kind {
        ShaderInputType::CBuffer => Table::Cbv,
        ShaderInputType::Sampler => Table::Sampler,
        ShaderInputType::UavRwTyped
        | ShaderInputType::UavRwStructured
        | ShaderInputType::UavRwByteAddress
        | ShaderInputType::UavAppendStructured
        | ShaderInputType::UavConsumeStructured
        | ShaderInputType::UavRwStructuredWithCounter => Table::Uav,
        _ => Table::Srv,
    }
}

#[derive(Clone)]
enum Bound {
    Buffer(ID3D11Buffer),
    Srv(ID3D11ShaderResourceView),
    Uav(ID3D11UnorderedAccessView),
    Sampler(ID3D11SamplerState),
}

struct Slot {
    stage: Stage,
    table: Table,
    register: u32,
    count: u32,
}

struct Entry {
    table: Table,
    slots: Vec<Slot>,
    count: usize,
}

#[derive(Default, Clone)]
struct Values {
    values: Vec<Option<Bound>>,
    uav_count: u32,
    /// Per-stage constant buffers (material `$Globals` differ per stage under one name).
    stage_buffers: [Option<ID3D11Buffer>; Stage::COUNT],
    stage_mask: u32,
}

struct Run {
    stage: Stage,
    table: Table,
    start: u32,
    /// Register `start + i` gets one of these (entry, element) pairs; several when names alias a register.
    cells: Vec<Vec<(usize, usize)>>,
}

/// The by-name bindings of one pipeline (VS + PS [+ GS/HS/DS], or a CS).
pub struct ShaderBindings {
    programs: Vec<Rc<ShaderProgram>>,
    by_stage: [Option<Rc<ShaderProgram>>; Stage::COUNT],
    names: HashMap<String, usize>,
    entries: Vec<Entry>,
    runs: Vec<Run>,
    pixel_uavs: Option<Run>,
    values: RefCell<Vec<Values>>,
    version: Cell<u64>,
    applied_version: Cell<u64>,
}

const NOT_APPLIED: u64 = u64::MAX;

impl ShaderBindings {
    pub fn new(programs: &[Rc<ShaderProgram>]) -> Result<ShaderBindings> {
        if programs.is_empty() {
            bail!("a pipeline needs a program");
        }
        let mut by_stage: [Option<Rc<ShaderProgram>>; Stage::COUNT] = Default::default();
        for p in programs {
            if by_stage[p.stage as usize].replace(p.clone()).is_some() {
                bail!("two {:?} shaders in one pipeline", p.stage);
            }
        }
        if by_stage[Stage::Compute as usize].is_some() && programs.len() > 1 {
            bail!("a compute shader can't share a pipeline with graphics stages");
        }
        let mut names: HashMap<String, usize> = HashMap::new();
        let mut entries: Vec<Entry> = Vec::new();
        for p in programs {
            for r in &p.reflection.bindings {
                let table = table_of(r.kind);
                let index = *names.entry(r.name.clone()).or_insert_with(|| {
                    entries.push(Entry { table, slots: Vec::new(), count: 0 });
                    entries.len() - 1
                });
                let e = &mut entries[index];
                if e.table != table {
                    bail!("'{}' is a {:?} in one stage and a {table:?} in {:?}", r.name, e.table, p.stage);
                }
                let count = r.bind_count.max(1) as u32;
                e.slots.push(Slot { stage: p.stage, table, register: r.bind_point.max(0) as u32, count });
                e.count = e.count.max(count as usize);
            }
        }
        let (runs, pixel_uavs) = build_runs(&entries);
        let values = entries.iter().map(|e| Values { values: vec![None; e.count], uav_count: u32::MAX, ..Values::default() }).collect();
        Ok(ShaderBindings {
            programs: programs.to_vec(),
            by_stage,
            names,
            entries,
            runs,
            pixel_uavs,
            values: RefCell::new(values),
            version: Cell::new(0),
            applied_version: Cell::new(NOT_APPLIED),
        })
    }

    pub fn programs(&self) -> &[Rc<ShaderProgram>] {
        &self.programs
    }

    pub fn get(&self, stage: Stage) -> Option<&Rc<ShaderProgram>> {
        self.by_stage[stage as usize].as_ref()
    }

    /// True when some stage reflects a resource of this name.
    pub fn uses(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }

    fn set(&self, name: &str, table: Table, value: Option<Bound>, element: usize) -> Result<bool> {
        let Some(&i) = self.names.get(name) else { return Ok(false) };
        let e = &self.entries[i];
        if e.table != table {
            bail!("'{name}' is a {:?}, not a {table:?}", e.table);
        }
        if element >= e.count {
            bail!("'{name}' has {} element(s)", e.count);
        }
        let mut values = self.values.borrow_mut();
        let slot = &mut values[i].values[element];
        if !same(slot.as_ref(), value.as_ref()) {
            *slot = value;
            self.version.set(self.version.get() + 1);
        }
        Ok(true)
    }

    pub fn try_set_constant_buffer(&self, name: &str, buffer: Option<&ID3D11Buffer>) -> Result<bool> {
        self.set(name, Table::Cbv, buffer.map(|b| Bound::Buffer(b.clone())), 0)
    }

    pub fn try_set_resource(&self, name: &str, srv: Option<&ID3D11ShaderResourceView>) -> Result<bool> {
        self.set(name, Table::Srv, srv.map(|v| Bound::Srv(v.clone())), 0)
    }

    pub fn try_set_sampler(&self, name: &str, sampler: Option<&ID3D11SamplerState>) -> Result<bool> {
        self.set(name, Table::Sampler, sampler.map(|s| Bound::Sampler(s.clone())), 0)
    }

    pub fn try_set_uav(&self, name: &str, uav: Option<&ID3D11UnorderedAccessView>, initial_count: u32) -> Result<bool> {
        if !self.set(name, Table::Uav, uav.map(|u| Bound::Uav(u.clone())), 0)? {
            return Ok(false);
        }
        let i = self.names[name];
        let mut values = self.values.borrow_mut();
        if values[i].uav_count != initial_count {
            values[i].uav_count = initial_count;
            self.version.set(self.version.get() + 1);
        }
        Ok(true)
    }

    /// A constant buffer for one stage only (`$Globals` differ between VS and PS); wins over a name-wide one.
    pub fn try_set_stage_constant_buffer(&self, stage: Stage, name: &str, buffer: Option<&ID3D11Buffer>) -> bool {
        let Some(&i) = self.names.get(name) else { return false };
        if !self.entries[i].slots.iter().any(|s| s.stage == stage && s.table == Table::Cbv) {
            return false;
        }
        let mut values = self.values.borrow_mut();
        values[i].stage_buffers[stage as usize] = buffer.cloned();
        values[i].stage_mask |= 1 << stage as u32;
        self.version.set(self.version.get() + 1);
        true
    }

    pub fn set_constant_buffer(&self, name: &str, buffer: &ID3D11Buffer) -> Result<()> {
        require(self.try_set_constant_buffer(name, Some(buffer))?, name)
    }

    pub fn set_resource(&self, name: &str, srv: &ID3D11ShaderResourceView) -> Result<()> {
        require(self.try_set_resource(name, Some(srv))?, name)
    }

    pub fn set_sampler(&self, name: &str, sampler: &ID3D11SamplerState) -> Result<()> {
        require(self.try_set_sampler(name, Some(sampler))?, name)
    }

    pub fn set_uav(&self, name: &str, uav: &ID3D11UnorderedAccessView) -> Result<()> {
        require(self.try_set_uav(name, Some(uav), u32::MAX)?, name)
    }

    /// Reflected names nothing is assigned to (they read zeros / black).
    pub fn unassigned(&self) -> Vec<String> {
        let values = self.values.borrow();
        let mut list: Vec<String> = self
            .names
            .iter()
            .filter(|&(_, &i)| {
                let v = &values[i];
                let none = v.values.iter().all(Option::is_none);
                let staged = self.entries[i].slots.iter().all(|s| v.stage_mask & (1 << s.stage as u32) != 0 && v.stage_buffers[s.stage as usize].is_some());
                none && !staged
            })
            .map(|(n, _)| n.clone())
            .collect();
        list.sort();
        list
    }

    /// Sets the pipeline's shaders (other graphics stages cleared) and binds every declared register. `previous` is
    /// the pipeline applied just before with nothing else touching the shader stages: shaders it set aren't set again,
    /// and re-applying the same unchanged pipeline does nothing.
    pub fn apply(&self, ctx: &ID3D11DeviceContext, previous: Option<&ShaderBindings>) {
        let same_pipeline = previous.is_some_and(|p| std::ptr::eq(p, self));
        if same_pipeline && self.applied_version.get() == self.version.get() {
            return;
        }
        let prev = previous.map(|p| &p.by_stage);
        // SAFETY: live shader objects of this device, or null to clear a stage.
        unsafe {
            if let Some(cs) = &self.by_stage[Stage::Compute as usize] {
                if !prev.is_some_and(|p| same_program(p[Stage::Compute as usize].as_ref(), Some(cs)))
                    && let ShaderObject::Compute(s) = &cs.object
                {
                    ctx.CSSetShader(s, None);
                }
            } else {
                // A compute pipeline before this one says nothing about the graphics stages.
                let prev = prev.filter(|p| p[Stage::Compute as usize].is_none());
                let changed = |s: Stage| !prev.is_some_and(|p| same_program(p[s as usize].as_ref(), self.by_stage[s as usize].as_ref()));
                if changed(Stage::Vertex) {
                    ctx.VSSetShader(self.object_of(Stage::Vertex).and_then(|o| if let ShaderObject::Vertex(s) = o { Some(s) } else { None }), None);
                }
                if changed(Stage::Hull) {
                    ctx.HSSetShader(self.object_of(Stage::Hull).and_then(|o| if let ShaderObject::Hull(s) = o { Some(s) } else { None }), None);
                }
                if changed(Stage::Domain) {
                    ctx.DSSetShader(self.object_of(Stage::Domain).and_then(|o| if let ShaderObject::Domain(s) = o { Some(s) } else { None }), None);
                }
                if changed(Stage::Geometry) {
                    ctx.GSSetShader(self.object_of(Stage::Geometry).and_then(|o| if let ShaderObject::Geometry(s) = o { Some(s) } else { None }), None);
                }
                if changed(Stage::Pixel) {
                    ctx.PSSetShader(self.object_of(Stage::Pixel).and_then(|o| if let ShaderObject::Pixel(s) = o { Some(s) } else { None }), None);
                }
            }
        }
        let values = self.values.borrow();
        for run in &self.runs {
            self.bind_run(ctx, run, &values, false);
        }
        if let Some(run) = &self.pixel_uavs {
            self.bind_run(ctx, run, &values, false);
        }
        self.applied_version.set(self.version.get());
    }

    fn object_of(&self, stage: Stage) -> Option<&ShaderObject> {
        self.by_stage[stage as usize].as_ref().map(|p| &p.object)
    }

    /// Unbinds every register this pipeline declares (so its outputs can be read next).
    pub fn unbind(&self, ctx: &ID3D11DeviceContext) {
        let values = self.values.borrow();
        for run in &self.runs {
            self.bind_run(ctx, run, &values, true);
        }
        if let Some(run) = &self.pixel_uavs {
            self.bind_run(ctx, run, &values, true);
        }
        self.applied_version.set(NOT_APPLIED);
    }

    fn resolve(&self, cell: &[(usize, usize)], stage: Stage, values: &[Values]) -> Option<Bound> {
        let mut out = None;
        for &(e, element) in cell {
            let v = &values[e];
            let value = if v.stage_mask & (1 << stage as u32) != 0 {
                v.stage_buffers[stage as usize].clone().map(Bound::Buffer)
            } else {
                v.values.get(element).cloned().flatten()
            };
            if value.is_some() {
                out = value;
            }
        }
        out
    }

    fn uav_count(cell: &[(usize, usize)], values: &[Values]) -> u32 {
        let mut count = u32::MAX;
        for &(e, element) in cell {
            if matches!(values[e].values.get(element), Some(Some(Bound::Uav(_)))) {
                count = values[e].uav_count;
            }
        }
        count
    }

    fn bind_run(&self, ctx: &ID3D11DeviceContext, run: &Run, values: &[Values], null: bool) {
        let n = run.cells.len();
        let get = |i: usize| if null { None } else { self.resolve(&run.cells[i], run.stage, values) };
        // SAFETY: the arrays hold `n` live objects or nulls and outlive each call; slots are those the stage's reflection
        // declared.
        unsafe {
            match run.table {
                Table::Cbv => {
                    let list: Vec<Option<ID3D11Buffer>> = (0..n).map(|i| if let Some(Bound::Buffer(b)) = get(i) { Some(b) } else { None }).collect();
                    let l = Some(list.as_slice());
                    match run.stage {
                        Stage::Vertex => ctx.VSSetConstantBuffers(run.start, l),
                        Stage::Hull => ctx.HSSetConstantBuffers(run.start, l),
                        Stage::Domain => ctx.DSSetConstantBuffers(run.start, l),
                        Stage::Geometry => ctx.GSSetConstantBuffers(run.start, l),
                        Stage::Pixel => ctx.PSSetConstantBuffers(run.start, l),
                        Stage::Compute => ctx.CSSetConstantBuffers(run.start, l),
                    }
                }
                Table::Srv => {
                    let list: Vec<Option<ID3D11ShaderResourceView>> = (0..n).map(|i| if let Some(Bound::Srv(b)) = get(i) { Some(b) } else { None }).collect();
                    let l = Some(list.as_slice());
                    match run.stage {
                        Stage::Vertex => ctx.VSSetShaderResources(run.start, l),
                        Stage::Hull => ctx.HSSetShaderResources(run.start, l),
                        Stage::Domain => ctx.DSSetShaderResources(run.start, l),
                        Stage::Geometry => ctx.GSSetShaderResources(run.start, l),
                        Stage::Pixel => ctx.PSSetShaderResources(run.start, l),
                        Stage::Compute => ctx.CSSetShaderResources(run.start, l),
                    }
                }
                Table::Sampler => {
                    let list: Vec<Option<ID3D11SamplerState>> = (0..n).map(|i| if let Some(Bound::Sampler(b)) = get(i) { Some(b) } else { None }).collect();
                    let l = Some(list.as_slice());
                    match run.stage {
                        Stage::Vertex => ctx.VSSetSamplers(run.start, l),
                        Stage::Hull => ctx.HSSetSamplers(run.start, l),
                        Stage::Domain => ctx.DSSetSamplers(run.start, l),
                        Stage::Geometry => ctx.GSSetSamplers(run.start, l),
                        Stage::Pixel => ctx.PSSetSamplers(run.start, l),
                        Stage::Compute => ctx.CSSetSamplers(run.start, l),
                    }
                }
                Table::Uav => {
                    let list: Vec<Option<ID3D11UnorderedAccessView>> = (0..n).map(|i| if let Some(Bound::Uav(b)) = get(i) { Some(b) } else { None }).collect();
                    let counts: Vec<u32> = (0..n).map(|i| if null { u32::MAX } else { Self::uav_count(&run.cells[i], values) }).collect();
                    if run.stage == Stage::Pixel {
                        // PS UAVs share the output-merger slots: keep the bound targets.
                        // Through the vtable: the wrapper derives the RTV count from a slice, and "keep the targets"
                        // needs the count D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL with no array.
                        use windows::core::Interface;
                        (Interface::vtable(ctx).OMSetRenderTargetsAndUnorderedAccessViews)(
                            ctx.as_raw(),
                            D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL,
                            std::ptr::null(),
                            std::ptr::null_mut(),
                            run.start,
                            n as u32,
                            list.as_ptr().cast(),
                            counts.as_ptr(),
                        );
                    } else {
                        ctx.CSSetUnorderedAccessViews(run.start, n as u32, Some(list.as_ptr()), Some(counts.as_ptr()));
                    }
                }
            }
        }
    }
}

fn same_program(a: Option<&Rc<ShaderProgram>>, b: Option<&Rc<ShaderProgram>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn same(a: Option<&Bound>, b: Option<&Bound>) -> bool {
    use windows::core::Interface;
    match (a, b) {
        (None, None) => true,
        (Some(Bound::Buffer(x)), Some(Bound::Buffer(y))) => x.as_raw() == y.as_raw(),
        (Some(Bound::Srv(x)), Some(Bound::Srv(y))) => x.as_raw() == y.as_raw(),
        (Some(Bound::Uav(x)), Some(Bound::Uav(y))) => x.as_raw() == y.as_raw(),
        (Some(Bound::Sampler(x)), Some(Bound::Sampler(y))) => x.as_raw() == y.as_raw(),
        _ => false,
    }
}

fn require(ok: bool, name: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(anyhow!("no stage of this pipeline declares '{name}'")) }
}

fn build_runs(entries: &[Entry]) -> (Vec<Run>, Option<Run>) {
    let mut registers: BTreeMap<(Stage, Table, u32), Vec<(usize, usize)>> = BTreeMap::new();
    for (ei, e) in entries.iter().enumerate() {
        for s in &e.slots {
            for i in 0..s.count {
                registers.entry((s.stage, s.table, s.register + i)).or_default().push((ei, i as usize));
            }
        }
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut pixel: Vec<(u32, Vec<(usize, usize)>)> = Vec::new();
    for ((stage, table, register), cell) in registers {
        if stage == Stage::Pixel && table == Table::Uav {
            pixel.push((register, cell));
            continue;
        }
        match runs.last_mut() {
            Some(r) if r.stage == stage && r.table == table && r.start + r.cells.len() as u32 == register => r.cells.push(cell),
            _ => runs.push(Run { stage, table, start: register, cells: vec![cell] }),
        }
    }
    let pixel_uavs = match (pixel.first(), pixel.last()) {
        (Some(&(first, _)), Some(&(last, _))) => {
            let mut cells = vec![Vec::new(); (last - first + 1) as usize];
            for (r, cell) in pixel {
                cells[(r - first) as usize] = cell;
            }
            Some(Run { stage: Stage::Pixel, table: Table::Uav, start: first, cells })
        }
        _ => None,
    };
    (runs, pixel_uavs)
}
