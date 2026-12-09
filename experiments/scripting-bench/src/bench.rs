//! Workloads, native baselines and every candidate design.
#![allow(clippy::too_many_arguments)]

use crate::builtin::{BuiltinOpts, CMD_SIZE, ColDesc, FIELDS, Layout};
use crate::wasm::{self, BuiltinState, Knobs};
use anyhow::{Result, anyhow, bail};
use bevy_ecs::entity::Entity;
use bevy_ecs::prelude::*;
use bevy_ecs::query::QueryState;
use bevy_math::Vec3;
use bevy_transform::components::Transform;
use std::hint::black_box;
use std::mem::offset_of;
use std::time::{Duration, Instant};
use wasmtime::{Memory, ResourceLimiter, Store, TypedFunc};

// ------------------------------------------------------------------ components

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Vel(pub Vec3);
#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Health(pub f32);
#[derive(Component, Clone, Copy)]
pub struct Target(pub Entity);

const _: () = {
    // Vec3 must be three packed f32s for the builtin field offsets.
    assert!(std::mem::size_of::<Vec3>() == 12);
    assert!(offset_of!(Vec3, x) == 0 && offset_of!(Vec3, y) == 4 && offset_of!(Vec3, z) == 8);
};

pub const DT: f32 = 1.0 / 60.0;

// ------------------------------------------------------------------- workloads

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum W {
    W1,
    W2,
    W3,
    W4,
    W5,
    W6,
    W7,
    W8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Design {
    Native,
    A,
    B,
    B2,
    B2Neq,
    C,
    CSoa,
    C2,
    D,
    D2,
    E,
}

impl Design {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "native" => Self::Native,
            "A" => Self::A,
            "B" => Self::B,
            "B2" => Self::B2,
            "B2neq" => Self::B2Neq,
            "C" => Self::C,
            "Csoa" => Self::CSoa,
            "C2" => Self::C2,
            "D" => Self::D,
            "D2" => Self::D2,
            "E" => Self::E,
            _ => return None,
        })
    }
}

/// Which columns a workload's script needs.
#[derive(Clone, Copy, Debug)]
struct Need {
    pos: bool,
    pos_w: bool,
    vel: bool,
    health: bool,
    target: bool,
    cmds: bool,
}

fn need(w: W, d: Design) -> Need {
    let n = Need { pos: true, pos_w: false, vel: false, health: false, target: false, cmds: false };
    match w {
        W::W1 => n,
        W::W2 | W::W7 => Need { pos_w: true, vel: true, ..n },
        W::W3 => Need { pos_w: true, ..n },
        W::W4 => Need { pos_w: true, target: true, ..n },
        W::W5 => Need { pos_w: true, vel: true, health: d != Design::E, ..n },
        W::W6 => Need { cmds: true, ..n },
        W::W8 => Need { pos: false, ..n },
    }
}

fn export_name(w: W, d: Design) -> &'static str {
    match w {
        W::W1 => "w1",
        W::W2 | W::W7 => "w2",
        W::W3 => "w3",
        W::W4 => "w4",
        W::W5 if d == Design::E => "w5e",
        W::W5 => "w5",
        W::W6 => "w6",
        W::W8 => "w8",
    }
}

/// Deterministic test data.
struct Lcg(u64);
impl Lcg {
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 200.0 - 100.0
    }
}

pub fn make_world(w: W, d: Design, n: usize) -> World {
    let mut world = World::new();
    let mut r = Lcg(42);
    let mut ents = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Transform::from_xyz(r.f(), r.f(), r.f());
        let v = Vel(Vec3::new(r.f(), r.f(), r.f()));
        let e = match w {
            W::W1 | W::W3 | W::W6 => world.spawn(t).id(),
            W::W2 | W::W7 => world.spawn((t, v)).id(),
            W::W4 => world.spawn((t, Target(Entity::PLACEHOLDER))).id(),
            W::W5 => {
                let h = Health(r.f().abs());
                if d == Design::E { world.spawn((t, v)).id() } else { world.spawn((t, v, h)).id() }
            }
            W::W8 => break,
        };
        ents.push(e);
    }
    if w == W::W4 {
        for (i, &e) in ents.iter().enumerate() {
            // 1% of targets are stale/invalid handles.
            let t = if i % 100 == 99 { Entity::PLACEHOLDER } else { ents[(i * 7919 + 13) % n] };
            if let Some(mut tg) = world.get_mut::<Target>(e) {
                tg.0 = t;
            }
        }
    }
    world.clear_trackers();
    world
}

// -------------------------------------------------------------- frame runners

pub trait Runner {
    fn frame(&mut self, world: &mut World, frame: u32) -> Result<()>;
    /// Host<->guest transitions per frame (host calls into guest + guest calls
    /// into host functions). Builtin calls are not transitions.
    fn crossings(&self) -> u64;
    fn mem(&self) -> MemInfo;
    /// Time spent inside guest calls during the last frame.
    fn call_time(&self) -> Duration {
        Duration::ZERO
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemInfo {
    /// Sum of guest linear memory sizes over all instances.
    pub guest_linear: usize,
    /// Host-side staging bytes (buffers kept between frames).
    pub host_staging: usize,
    /// Compiled code image size (shared by all instances).
    pub code: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cold {
    pub compile: Duration,
    pub instantiate_per: Duration,
    pub first_frame: Duration,
}

// ---------------------------------------------------------------- native

pub struct Native {
    w: W,
    scripts: usize,
    q1: QueryState<&'static Transform>,
    q2: QueryState<(&'static mut Transform, &'static Vel)>,
    q3: QueryState<&'static mut Transform>,
    q4a: QueryState<&'static Target>,
    q5: QueryState<(&'static mut Transform, &'static Vel, &'static mut Health)>,
    q6: QueryState<(Entity, &'static Transform)>,
    tmp: Vec<Vec3>,
    acc: Vec<f32>,
}

impl Native {
    pub fn new(world: &mut World, w: W, scripts: usize) -> Self {
        Self {
            w,
            scripts,
            q1: world.query(),
            q2: world.query(),
            q3: world.query(),
            q4a: world.query(),
            q5: world.query_filtered(),
            q6: world.query(),
            tmp: Vec::new(),
            acc: vec![0.0; scripts],
        }
    }
}

impl Runner for Native {
    fn frame(&mut self, world: &mut World, frame: u32) -> Result<()> {
        match self.w {
            W::W1 => {
                let mut s = 0.0;
                for t in self.q1.iter(world) {
                    s += t.translation.x + t.translation.y + t.translation.z;
                }
                black_box(s);
            }
            W::W2 | W::W7 => {
                for (mut t, v) in self.q2.iter_mut(world) {
                    t.translation += v.0 * DT;
                }
            }
            W::W3 => {
                let k = frame as usize % 100;
                for (i, mut t) in self.q3.iter_mut(world).enumerate() {
                    if i % 100 == k && t.translation.y > -1.0e9 {
                        t.translation.x += DT;
                    }
                }
            }
            W::W4 => {
                // Read targets' positions, then write (idiomatic two-phase).
                self.tmp.clear();
                let (q4a, q1) = (&mut self.q4a, &mut self.q1);
                for tg in q4a.iter(world) {
                    self.tmp.push(q1.get(world, tg.0).map_or(Vec3::NAN, |t| t.translation));
                }
                for (t, tp) in self.q3.iter_mut(world).zip(&self.tmp) {
                    if !tp.is_nan() {
                        let mut t = t;
                        let p = t.translation;
                        t.translation = p + (*tp - p) * DT * 0.1;
                    }
                }
            }
            W::W5 => {
                for (mut t, v, mut h) in self.q5.iter_mut(world) {
                    t.translation += v.0 * DT;
                    let x = h.0 - DT;
                    h.0 = if x < 0.0 { 100.0 } else { x };
                }
            }
            W::W6 => {
                let k = frame as usize % 100;
                let mut kill = Vec::new();
                let mut spawn = Vec::new();
                for (i, (e, t)) in self.q6.iter(world).enumerate() {
                    if i % 100 == k {
                        kill.push(e);
                        spawn.push(Vec3::new(t.translation.x, t.translation.y, 1.0));
                    }
                }
                for e in kill {
                    world.despawn(e);
                }
                for p in spawn {
                    world.spawn(Transform::from_translation(p));
                }
            }
            W::W8 => {
                for a in &mut self.acc {
                    *a = black_box(*a + DT * 1.0 + frame as f32 * DT * 1e-6);
                }
            }
        }
        let _ = self.scripts;
        Ok(())
    }
    fn crossings(&self) -> u64 {
        0
    }
    fn mem(&self) -> MemInfo {
        MemInfo::default()
    }
}

// ------------------------------------------------------- shared staging code

/// Resource limiter used by every store: records linear memory size and caps
/// it (Phase 5: memory exhaustion must fail the guest, not the host).
pub struct Lim {
    pub mem_bytes: usize,
    pub max: usize,
}
impl Default for Lim {
    fn default() -> Self {
        Self { mem_bytes: 0, max: 64 << 20 }
    }
}
impl ResourceLimiter for Lim {
    fn memory_growing(&mut self, cur: usize, desired: usize, _max: Option<usize>) -> wasmtime::Result<bool> {
        if desired > self.max {
            return Ok(false);
        }
        self.mem_bytes += desired - cur;
        Ok(true)
    }
    fn table_growing(&mut self, _cur: usize, desired: usize, _max: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired <= 10_000)
    }
}

type RQ = (
    Entity,
    &'static Transform,
    Option<&'static Vel>,
    Option<&'static Health>,
    Option<&'static Target>,
);
type WQ = (&'static mut Transform, Option<&'static mut Health>);

/// Raw output columns for one group of rows (host Vec or guest memory).
#[derive(Clone, Copy)]
struct Sink {
    pos: *mut u32,
    vel: *mut u32,
    health: *mut u32,
    target: *mut u32,
    rows: usize,
    /// u32 index of field `f` of row `r` (AoS: r*w+f; SoA: f*rows_total+r).
    soa_n: usize,
}

#[inline(always)]
fn ix(soa_n: usize, w: usize, r: usize, f: usize) -> usize {
    if soa_n != 0 { f * soa_n + r } else { r * w + f }
}

/// Resolve a target handle to its row, or u32::MAX if stale or not in the
/// single table this benchmark uses.
#[inline]
fn target_row(world: &World, table: Option<bevy_ecs::storage::TableId>, e: Entity) -> u32 {
    match world.entities().get_spawned(e) {
        Ok(loc) if Some(loc.table_id) == table => loc.table_row.index_u32(),
        _ => u32::MAX,
    }
}

/// Pack rows into per-group sinks. Returns the row->entity list.
fn pack(world: &World, rq: &mut QueryState<RQ>, nd: Need, ents: &mut Vec<Entity>, sinks: &[Sink], group: usize) {
    ents.clear();
    let mut table = None;
    for (i, (e, t, v, h, tg)) in rq.iter(world).enumerate() {
        if i == 0 {
            table = world.entities().get_spawned(e).ok().map(|l| l.table_id);
        }
        ents.push(e);
        let s = &sinks[i / group];
        let r = i % group;
        debug_assert!(r < s.rows);
        // SAFETY: every sink pointer was checked to hold `rows` rows of its
        // column width (see `checked_sink`).
        unsafe {
            if nd.pos {
                for f in 0..3 {
                    *s.pos.add(ix(s.soa_n, 3, r, f)) = t.translation[f].to_bits();
                }
            }
            if nd.vel
                && let Some(v) = v
            {
                for f in 0..3 {
                    *s.vel.add(ix(s.soa_n, 3, r, f)) = v.0[f].to_bits();
                }
            }
            if nd.health
                && let Some(h) = h
            {
                *s.health.add(r) = h.0.to_bits();
            }
            if nd.target
                && let Some(tg) = tg
            {
                *s.target.add(r) = target_row(world, table, tg.0);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Write every row back (marks every row changed).
    All,
    /// `set_if_neq`-style compare first.
    Neq,
    /// Only rows whose dirty byte is set.
    Dirty,
}

/// Write writable columns back. `dirty` is a per-row flag array per group.
fn unpack(world: &mut World, wq: &mut QueryState<WQ>, nd: Need, srcs: &[Sink], group: usize, mode: Mode, dirty: &[*mut u8]) {
    if !nd.pos_w && !nd.health {
        return;
    }
    for (i, (mut t, h)) in wq.iter_mut(world).enumerate() {
        let s = &srcs[i / group];
        let r = i % group;
        // SAFETY: as in `pack`.
        unsafe {
            if mode == Mode::Dirty && *dirty[i / group].add(r) == 0 {
                continue;
            }
            if nd.pos_w {
                let p = Vec3::new(
                    f32::from_bits(*s.pos.add(ix(s.soa_n, 3, r, 0))),
                    f32::from_bits(*s.pos.add(ix(s.soa_n, 3, r, 1))),
                    f32::from_bits(*s.pos.add(ix(s.soa_n, 3, r, 2))),
                );
                if mode == Mode::Neq {
                    if t.translation != p {
                        t.translation = p;
                    }
                } else {
                    t.translation = p;
                }
            }
            if nd.health
                && let Some(mut h) = h
            {
                let v = f32::from_bits(*s.health.add(r));
                if mode != Mode::Neq || h.0 != v {
                    h.0 = v;
                }
            }
        }
    }
}


type RQc = (
    Entity,
    &'static Transform,
    Option<&'static Vel>,
    Option<&'static Health>,
    Option<&'static Target>,
);
type WQc = (&'static mut Transform, Option<&'static mut Health>);

/// Split global rows `base..base+n` of a chunk into (group, local row, chunk
/// offset, length) runs, so inner loops need no division.
fn runs(base: usize, n: usize, group: usize) -> impl Iterator<Item = (usize, usize, usize, usize)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= n {
            return None;
        }
        let g = (base + at) / group;
        let local = (base + at) % group;
        let len = (group - local).min(n - at);
        let r = (g, local, at, len);
        at += len;
        Some(r)
    })
}

/// Fast pack: walk contiguous table slices; one tight loop per (chunk, group).
fn pack_fast(world: &World, q: &mut QueryState<RQc>, nd: Need, ents: &mut Vec<Entity>, sinks: &[Sink], group: usize) -> Result<()> {
    ents.clear();
    let mut base = 0;
    let mut table = None;
    for (es, ts, vs, hs, tgs) in q.contiguous_iter(world).map_err(|e| anyhow!("{e:?}"))? {
        if table.is_none() {
            table = es.first().and_then(|&e| world.entities().get_spawned(e).ok()).map(|l| l.table_id);
        }
        ents.extend_from_slice(es);
        for (g, local, at, len) in runs(base, es.len(), group) {
            let s = &sinks[g];
            assert!(local + len <= s.rows);
            // SAFETY: sinks were checked to hold `rows` rows per column.
            unsafe {
                if nd.pos {
                    if s.soa_n == 0 {
                        let out = std::slice::from_raw_parts_mut(s.pos.add(local * 3), len * 3);
                        for (o, t) in out.chunks_exact_mut(3).zip(&ts[at..at + len]) {
                            o[0] = t.translation.x.to_bits();
                            o[1] = t.translation.y.to_bits();
                            o[2] = t.translation.z.to_bits();
                        }
                    } else {
                        for f in 0..3 {
                            let out = std::slice::from_raw_parts_mut(s.pos.add(f * s.soa_n + local), len);
                            for (o, t) in out.iter_mut().zip(&ts[at..at + len]) {
                                *o = t.translation[f].to_bits();
                            }
                        }
                    }
                }
                if nd.vel
                    && let Some(vs) = vs
                {
                    if s.soa_n == 0 {
                        let out = std::slice::from_raw_parts_mut(s.vel.add(local * 3), len * 3);
                        for (o, v) in out.chunks_exact_mut(3).zip(&vs[at..at + len]) {
                            o[0] = v.0.x.to_bits();
                            o[1] = v.0.y.to_bits();
                            o[2] = v.0.z.to_bits();
                        }
                    } else {
                        for f in 0..3 {
                            let out = std::slice::from_raw_parts_mut(s.vel.add(f * s.soa_n + local), len);
                            for (o, v) in out.iter_mut().zip(&vs[at..at + len]) {
                                *o = v.0[f].to_bits();
                            }
                        }
                    }
                }
                if nd.health
                    && let Some(hs) = hs
                {
                    let out = std::slice::from_raw_parts_mut(s.health.add(local), len);
                    for (o, h) in out.iter_mut().zip(&hs[at..at + len]) {
                        *o = h.0.to_bits();
                    }
                }
                if nd.target
                    && let Some(tgs) = tgs
                {
                    let out = std::slice::from_raw_parts_mut(s.target.add(local), len);
                    for (o, t) in out.iter_mut().zip(&tgs[at..at + len]) {
                        *o = target_row(world, table, t.0);
                    }
                }
            }
        }
        base += es.len();
    }
    Ok(())
}

/// Fast unpack through contiguous slices, with change detection per `mode`.
fn unpack_fast(world: &mut World, q: &mut QueryState<WQc>, nd: Need, srcs: &[Sink], group: usize, mode: Mode, dirty: &[*mut u8]) -> Result<()> {
    if !nd.pos_w && !nd.health {
        return Ok(());
    }
    let mut base = 0;
    for (ts, hs) in q.contiguous_iter_mut(world).map_err(|e| anyhow!("{e:?}"))? {
        let n = ts.len();
        let this = ts.this_run_tick();
        let (tvals, mut tticks) = bevy_ecs::change_detection::ContiguousMut::bypass_change_detection_split(ts);
        let tticks = tticks.changed_mut();
        let mut hsplit = hs.map(bevy_ecs::change_detection::ContiguousMut::bypass_change_detection_split);
        for (g, local, at, len) in runs(base, n, group) {
            let s = &srcs[g];
            assert!(local + len <= s.rows);
            // SAFETY: as in `pack_fast`.
            unsafe {
                let d = if mode == Mode::Dirty { Some(std::slice::from_raw_parts(dirty[g].add(local), len)) } else { None };
                if nd.pos_w {
                    let vals = &mut tvals[at..at + len];
                    let ticks = &mut tticks[at..at + len];
                    let get = |r: usize, f: usize| -> f32 {
                        f32::from_bits(if s.soa_n == 0 { *s.pos.add((local + r) * 3 + f) } else { *s.pos.add(f * s.soa_n + local + r) })
                    };
                    for r in 0..len {
                        let p = Vec3::new(get(r, 0), get(r, 1), get(r, 2));
                        let write = match mode {
                            Mode::All => true,
                            Mode::Neq => vals[r].translation != p,
                            Mode::Dirty => d.is_some_and(|d| d[r] != 0),
                        };
                        if write {
                            vals[r].translation = p;
                            ticks[r] = this;
                        }
                    }
                }
                if nd.health
                    && let Some((hv, ht)) = hsplit.as_mut()
                {
                    let vals = &mut hv[at..at + len];
                    let ticks = &mut ht.changed_mut()[at..at + len];
                    for r in 0..len {
                        let v = f32::from_bits(*s.health.add(local + r));
                        let write = match mode {
                            Mode::All => true,
                            Mode::Neq => vals[r].0 != v,
                            Mode::Dirty => d.is_some_and(|d| d[r] != 0),
                        };
                        if write {
                            vals[r].0 = v;
                            ticks[r] = this;
                        }
                    }
                }
            }
        }
        base += n;
    }
    Ok(())
}

/// Row count from table lengths (O(tables), not O(rows)).
fn dense_len(world: &World, q: &mut QueryState<RQ>) -> usize {
    match q.contiguous_iter(world) {
        Ok(it) => it.map(|c| c.0.len()).sum(),
        Err(_) => q.iter(world).count(),
    }
}

fn do_pack(fast: bool, world: &World, q: &mut QueryState<RQ>, nd: Need, ents: &mut Vec<Entity>, sinks: &[Sink], group: usize) -> Result<()> {
    if fast {
        pack_fast(world, q, nd, ents, sinks, group)
    } else {
        pack(world, q, nd, ents, sinks, group);
        Ok(())
    }
}

fn do_unpack(fast: bool, world: &mut World, q: &mut QueryState<WQ>, nd: Need, srcs: &[Sink], group: usize, mode: Mode, dirty: &[*mut u8]) -> Result<()> {
    if fast {
        unpack_fast(world, q, nd, srcs, group, mode, dirty)
    } else {
        unpack(world, q, nd, srcs, group, mode, dirty);
        Ok(())
    }
}

fn apply_cmds(world: &mut World, ents: &[Entity], recs: &[[u32; 5]]) {
    for c in recs {
        match c[0] {
            1 => {
                if let Some(&e) = ents.get(c[1] as usize) {
                    world.despawn(e);
                }
            }
            2 => {
                let p = Vec3::new(f32::from_bits(c[2]), f32::from_bits(c[3]), f32::from_bits(c[4]));
                if p.is_finite() {
                    world.spawn(Transform::from_translation(p));
                }
            }
            _ => {}
        }
    }
}

fn rows_of(world: &mut World, w: W, scripts: usize) -> usize {
    if w == W::W8 {
        return 0;
    }
    let n = world.query::<&Transform>().iter(world).count();
    let _ = scripts;
    n
}

// ------------------------------------------------------- design A (Linker)

pub struct AState {
    world: *mut World,
    rows: Vec<Entity>,
    table: Option<bevy_ecs::storage::TableId>,
    cmds: Vec<[u32; 5]>,
    calls: u64,
    lim: Lim,
}
// SAFETY: the raw world pointer is only set during a call made from the
// thread that holds `&mut World`.
unsafe impl Send for AState {}

pub struct ARunner {
    w: W,
    k: Knobs,
    group: usize,
    stores: Vec<Store<AState>>,
    funcs: Vec<Run>,
    q: QueryState<Entity, With<Transform>>,
    pub cold: Cold,
    code: usize,
    last_crossings: u64,
    tcall: Duration,
}

impl ARunner {
    pub fn new(world: &mut World, w: W, scripts: usize, k: &Knobs) -> Result<Self> {
        let engine = k.engine(scripts as u32)?;
        let (module, compile, code) = wasm::compile_core(&engine, wasm::GUEST_CALLS)?;
        let mut linker = wasmtime::Linker::<AState>::new(&engine);
        fn trap() -> wasmtime::Error {
            wasmtime::format_err!("invalid access")
        }
        linker.func_wrap("ugc:ecs/data", "rows", |mut c: wasmtime::Caller<'_, AState>, _col: u32| -> u32 {
            c.data_mut().calls += 1;
            c.data().rows.len() as u32
        })?;
        linker.func_wrap(
            "ugc:ecs/data",
            "get-f32",
            |mut c: wasmtime::Caller<'_, AState>, col: u32, row: u32, f: u32| -> wasmtime::Result<f32> {
                let s = c.data_mut();
                s.calls += 1;
                let e = *s.rows.get(row as usize).ok_or_else(trap)?;
                // SAFETY: set for the duration of the call by `frame`.
                let w = unsafe { &*s.world };
                let f = (f as usize).min(2);
                Ok(match col {
                    0 => w.get::<Transform>(e).ok_or_else(trap)?.translation[f],
                    1 => w.get::<Vel>(e).ok_or_else(trap)?.0[f],
                    2 => w.get::<Health>(e).ok_or_else(trap)?.0,
                    _ => return Err(trap()),
                })
            },
        )?;
        linker.func_wrap(
            "ugc:ecs/data",
            "set-f32",
            |mut c: wasmtime::Caller<'_, AState>, col: u32, row: u32, f: u32, v: f32| -> wasmtime::Result<()> {
                let s = c.data_mut();
                s.calls += 1;
                let e = *s.rows.get(row as usize).ok_or_else(trap)?;
                // SAFETY: see above.
                let w = unsafe { &mut *s.world };
                let f = (f as usize).min(2);
                match col {
                    0 => w.get_mut::<Transform>(e).ok_or_else(trap)?.translation[f] = v,
                    2 => w.get_mut::<Health>(e).ok_or_else(trap)?.0 = v,
                    _ => return Err(trap()),
                }
                Ok(())
            },
        )?;
        linker.func_wrap(
            "ugc:ecs/data",
            "get-u32",
            |mut c: wasmtime::Caller<'_, AState>, col: u32, row: u32, _f: u32| -> wasmtime::Result<u32> {
                let s = c.data_mut();
                s.calls += 1;
                let e = *s.rows.get(row as usize).ok_or_else(trap)?;
                // SAFETY: see above.
                let w = unsafe { &*s.world };
                if col != 3 {
                    return Err(trap());
                }
                let t = w.get::<Target>(e).ok_or_else(trap)?.0;
                Ok(target_row(w, s.table, t))
            },
        )?;
        linker.func_wrap(
            "ugc:ecs/data",
            "cmd",
            |mut c: wasmtime::Caller<'_, AState>, op: u32, a: u32, x: f32, y: f32, z: f32| -> wasmtime::Result<()> {
                let s = c.data_mut();
                s.calls += 1;
                if s.cmds.len() >= 1 << 20 {
                    return Err(trap());
                }
                s.cmds.push([op, a, x.to_bits(), y.to_bits(), z.to_bits()]);
                Ok(())
            },
        )?;
        let pre = linker.instantiate_pre(&module)?;
        let mut stores = Vec::new();
        let mut funcs = Vec::new();
        let t = Instant::now();
        for _ in 0..scripts {
            let mut st = Store::new(
                &engine,
                AState { world: std::ptr::null_mut(), rows: vec![], table: None, cmds: vec![], calls: 0, lim: Lim::default() },
            );
            if k.limiter {
                st.limiter(|s| &mut s.lim);
            }
            wasm::arm(&mut st, k);
            let inst = pre.instantiate(&mut st)?;
            funcs.push(Run::get(&inst, &mut st, w, export_name(w, Design::A))?);
            stores.push(st);
        }
        let inst_t = t.elapsed() / scripts.max(1) as u32;
        let n = rows_of(world, w, scripts);
        Ok(Self {
            w,
            k: k.clone(),
            group: (n / scripts.max(1)).max(1),
            stores,
            funcs,
            q: world.query_filtered(),
            cold: Cold { compile, instantiate_per: inst_t, first_frame: Duration::ZERO },
            code,
            last_crossings: 0,
            tcall: Duration::ZERO,
        })
    }
}

/// Typed export, by workload signature.
pub enum Run {
    R(TypedFunc<(), f32>),
    F(TypedFunc<f32, ()>),
    FU(TypedFunc<(f32, u32), ()>),
    U(TypedFunc<u32, ()>),
    W8(TypedFunc<(f32, f32, u32), f32>),
}

impl Run {
    fn get<T>(inst: &wasmtime::Instance, st: &mut Store<T>, w: W, name: &str) -> Result<Self> {
        Ok(match w {
            W::W1 => Self::R(inst.get_typed_func(&mut *st, name)?),
            W::W2 | W::W4 | W::W5 | W::W7 => Self::F(inst.get_typed_func(&mut *st, name)?),
            W::W3 => Self::FU(inst.get_typed_func(&mut *st, name)?),
            W::W6 => Self::U(inst.get_typed_func(&mut *st, name)?),
            W::W8 => Self::W8(inst.get_typed_func(&mut *st, name)?),
        })
    }
    #[inline]
    fn call<T>(&self, st: &mut Store<T>, frame: u32) -> Result<()> {
        match self {
            Self::R(f) => {
                black_box(f.call(st, ())?);
            }
            Self::F(f) => f.call(st, DT)?,
            Self::FU(f) => f.call(st, (DT, frame))?,
            Self::U(f) => f.call(st, frame)?,
            Self::W8(f) => {
                black_box(f.call(st, (DT, frame as f32 * DT, frame))?);
            }
        }
        Ok(())
    }
}

/// Typed component export, by workload signature.
pub enum CRun {
    R(wasmtime::component::TypedFunc<(), (f32,)>),
    F(wasmtime::component::TypedFunc<(f32,), ()>),
    FU(wasmtime::component::TypedFunc<(f32, u32), ()>),
    U(wasmtime::component::TypedFunc<(u32,), ()>),
    W8(wasmtime::component::TypedFunc<(f32, f32, u32), (f32,)>),
}

impl CRun {
    fn get<T>(inst: &wasmtime::component::Instance, st: &mut Store<T>, w: W, name: &str) -> Result<Self> {
        Ok(match w {
            W::W1 => Self::R(inst.get_typed_func(&mut *st, name)?),
            W::W2 | W::W4 | W::W5 | W::W7 => Self::F(inst.get_typed_func(&mut *st, name)?),
            W::W3 => Self::FU(inst.get_typed_func(&mut *st, name)?),
            W::W6 => Self::U(inst.get_typed_func(&mut *st, name)?),
            W::W8 => Self::W8(inst.get_typed_func(&mut *st, name)?),
        })
    }
    #[inline]
    fn call<T: Send>(&self, st: &mut Store<T>, frame: u32) -> Result<()> {
        match self {
            Self::R(f) => {
                black_box(f.call(st, ())?);
            }
            Self::F(f) => f.call(st, (DT,))?,
            Self::FU(f) => f.call(st, (DT, frame))?,
            Self::U(f) => f.call(st, (frame,))?,
            Self::W8(f) => {
                black_box(f.call(st, (DT, frame as f32 * DT, frame))?);
            }
        }
        Ok(())
    }
}

#[allow(dead_code)]
fn call_args(w: W, frame: u32) -> Vec<wasmtime::Val> {
    use wasmtime::Val;
    match w {
        W::W1 => vec![],
        W::W2 | W::W7 | W::W4 | W::W5 => vec![Val::F32(DT.to_bits())],
        W::W3 => vec![Val::F32(DT.to_bits()), Val::I32(frame as i32)],
        W::W6 => vec![Val::I32(frame as i32)],
        W::W8 => vec![Val::F32(DT.to_bits()), Val::F32((frame as f32 * DT).to_bits()), Val::I32(frame as i32)],
    }
}

impl Runner for ARunner {
    fn frame(&mut self, world: &mut World, frame: u32) -> Result<()> {
        let ents: Vec<Entity> = self.q.iter(world).collect();
        let table = ents.first().and_then(|&e| world.entities().get_spawned(e).ok()).map(|l| l.table_id);
        let mut crossings = 0;
        let wp: *mut World = world;
        let mut all_cmds = Vec::new();
        let tcall = Instant::now();
        for (i, (st, f)) in self.stores.iter_mut().zip(&self.funcs).enumerate() {
            let lo = (i * self.group).min(ents.len());
            let hi = ((i + 1) * self.group).min(ents.len());
            {
                let s = st.data_mut();
                s.world = wp;
                s.rows.clear();
                s.rows.extend_from_slice(&ents[lo..hi]);
                s.table = table;
                s.calls = 0;
                s.cmds.clear();
            }
            wasm::arm(st, &self.k);
            let t0 = Instant::now();
            let r = f.call(&mut *st, frame);
            self.tcall += t0.elapsed();
            let s = st.data_mut();
            s.world = std::ptr::null_mut();
            r?;
            crossings += 1 + s.calls;
            all_cmds.extend_from_slice(&s.cmds);
        }
        self.tcall = tcall.elapsed();
        if self.w == W::W6 {
            apply_cmds(world, &ents, &all_cmds);
        }
        self.last_crossings = crossings;
        Ok(())
    }
    fn crossings(&self) -> u64 {
        self.last_crossings
    }
    fn call_time(&self) -> Duration {
        self.tcall
    }
    fn mem(&self) -> MemInfo {
        MemInfo {
            guest_linear: self.stores.iter().map(|s| s.data().lim.mem_bytes).sum(),
            host_staging: 0,
            code: self.code,
        }
    }
}

// --------------------------------------------- designs B, B2, B2neq, E (mem)

pub struct MemState {
    lim: Lim,
}

struct MemInst {
    store: Store<MemState>,
    mem: Memory,
    alloc: TypedFunc<(u32, u32), u32>,
    run: Run,
    cmds_ptr: TypedFunc<(), u32>,
    cmds_len: TypedFunc<(), u32>,
    /// Cached (rows, ptr) per column.
    cols: [(u32, u32); 4],
}

pub struct MemRunner {
    w: W,
    d: Design,
    k: Knobs,
    nd: Need,
    group: usize,
    insts: Vec<MemInst>,
    rq: QueryState<RQ>,
    wq: QueryState<WQ>,
    ents: Vec<Entity>,
    /// Host staging (design B only): pos, vel, health, target.
    stage: [Vec<u32>; 4],
    pub cold: Cold,
    code: usize,
    crossings: u64,
    tcall: Duration,
}

const WIDTH: [usize; 4] = [3, 3, 1, 1];

impl MemRunner {
    pub fn new(world: &mut World, w: W, d: Design, scripts: usize, k: &Knobs) -> Result<Self> {
        let engine = k.engine(scripts as u32)?;
        let bytes = if k.simd { wasm::GUEST_MEM_SIMD } else { wasm::GUEST_MEM };
        let (module, compile, code) = wasm::compile_core(&engine, bytes)?;
        let linker = wasmtime::Linker::<MemState>::new(&engine);
        let pre = linker.instantiate_pre(&module)?;
        let mut insts = Vec::new();
        let t = Instant::now();
        for _ in 0..scripts {
            let mut store = Store::new(&engine, MemState { lim: Lim::default() });
            if k.limiter {
                store.limiter(|s| &mut s.lim);
            }
            wasm::arm(&mut store, k);
            let inst = pre.instantiate(&mut store)?;
            let mem = inst.get_memory(&mut store, "memory").ok_or_else(|| anyhow!("memory"))?;
            let alloc = inst.get_typed_func(&mut store, "alloc")?;
            let name = if k.typed && matches!(w, W::W2 | W::W7) { "w2s" } else { export_name(w, d) };
            let run = Run::get(&inst, &mut store, w, name)?;
            let cmds_ptr = inst.get_typed_func(&mut store, "cmds_ptr")?;
            let cmds_len = inst.get_typed_func(&mut store, "cmds_len")?;
            insts.push(MemInst { store, mem, alloc, run, cmds_ptr, cmds_len, cols: [(u32::MAX, 0); 4] });
        }
        let inst_t = t.elapsed() / scripts.max(1) as u32;
        let n = rows_of(world, w, scripts);
        Ok(Self {
            w,
            d,
            k: k.clone(),
            nd: need(w, d),
            group: (n / scripts.max(1)).max(1),
            insts,
            rq: world.query(),
            wq: world.query(),
            ents: Vec::new(),
            stage: Default::default(),
            cold: Cold { compile, instantiate_per: inst_t, first_frame: Duration::ZERO },
            code,
            crossings: 0,
            tcall: Duration::ZERO,
        })
    }

    fn cols_needed(&self) -> [bool; 4] {
        [self.nd.pos, self.nd.vel, self.nd.health, self.nd.target]
    }
}

/// Make a sink over guest memory after checking every column fits.
fn guest_sink(mem: &Memory, store: &mut Store<MemState>, cols: &[(u32, u32); 4], need: [bool; 4], rows: usize) -> Result<Sink> {
    let base = mem.data_ptr(&*store);
    let size = mem.data_size(&*store);
    let mut p = [std::ptr::null_mut::<u32>(); 4];
    for c in 0..4 {
        if !need[c] {
            continue;
        }
        let (_, ptr) = cols[c];
        let end = ptr as usize + rows * WIDTH[c] * 4;
        if ptr % 4 != 0 || end > size {
            bail!("guest returned a bad buffer");
        }
        // SAFETY: in bounds of linear memory, checked above.
        p[c] = unsafe { base.add(ptr as usize) } as *mut u32;
    }
    Ok(Sink { pos: p[0], vel: p[1], health: p[2], target: p[3], rows, soa_n: 0 })
}

impl Runner for MemRunner {
    fn frame(&mut self, world: &mut World, frame: u32) -> Result<()> {
        let need = self.cols_needed();
        let n = dense_len(world, &mut self.rq);
        let scripts = self.insts.len();
        let group = self.group;
        let mut crossings = 0u64;
        // Make sure every instance has buffers of the right size.
        for (i, mi) in self.insts.iter_mut().enumerate() {
            let rows = (n.saturating_sub(i * group)).min(group) as u32;
            for c in 0..4 {
                if need[c] && mi.cols[c].0 != rows {
                    let p = mi.alloc.call(&mut mi.store, (c as u32, rows))?;
                    mi.cols[c] = (rows, p);
                    crossings += 1;
                }
            }
        }
        let use_guest_direct = self.d != Design::B;
        if self.nd.pos {
            if use_guest_direct {
                let mut sinks = Vec::with_capacity(scripts);
                for (i, mi) in self.insts.iter_mut().enumerate() {
                    let rows = (n.saturating_sub(i * group)).min(group);
                    sinks.push(guest_sink(&mi.mem, &mut mi.store, &mi.cols, need, rows)?);
                }
                do_pack(self.k.fastpack, world, &mut self.rq, self.nd, &mut self.ents, &sinks, group)?;
            } else {
                for c in 0..4 {
                    if need[c] {
                        self.stage[c].resize(n * WIDTH[c], 0);
                    }
                }
                let st = &mut self.stage;
                let sink = Sink {
                    pos: st[0].as_mut_ptr(),
                    vel: st[1].as_mut_ptr(),
                    health: st[2].as_mut_ptr(),
                    target: st[3].as_mut_ptr(),
                    rows: n,
                    soa_n: 0,
                };
                do_pack(self.k.fastpack, world, &mut self.rq, self.nd, &mut self.ents, &[sink], n.max(1))?;
                // memcpy host staging -> guest memory
                for (i, mi) in self.insts.iter_mut().enumerate() {
                    let lo = (i * group).min(n);
                    let hi = ((i + 1) * group).min(n);
                    for c in 0..4 {
                        if need[c] {
                            let src = &self.stage[c][lo * WIDTH[c]..hi * WIDTH[c]];
                            mi.mem.write(&mut mi.store, mi.cols[c].1 as usize, as_bytes(src))?;
                        }
                    }
                }
            }
        }
        // Run every instance.
        let mut cmds: Vec<[u32; 5]> = Vec::new();
        let tcall = Instant::now();
        for mi in &mut self.insts {
            wasm::arm(&mut mi.store, &self.k);
            mi.run.call(&mut mi.store, frame)?;
            crossings += 1;
            if self.nd.cmds {
                let p = mi.cmds_ptr.call(&mut mi.store, ())? as usize;
                let l = mi.cmds_len.call(&mut mi.store, ())? as usize;
                crossings += 2;
                let mut buf = vec![0u32; l.min(1 << 20) * 5];
                mi.mem.read(&mi.store, p, as_bytes_mut(&mut buf))?;
                cmds.extend(buf.chunks_exact(5).map(|c| [c[0], c[1], c[2], c[3], c[4]]));
            }
        }
        self.tcall = tcall.elapsed();
        // Write back.
        if self.nd.pos_w || self.nd.health {
            let mode = if self.d == Design::B2Neq { Mode::Neq } else { Mode::All };
            if use_guest_direct {
                let mut srcs = Vec::with_capacity(scripts);
                for (i, mi) in self.insts.iter_mut().enumerate() {
                    let rows = (n.saturating_sub(i * group)).min(group);
                    srcs.push(guest_sink(&mi.mem, &mut mi.store, &mi.cols, need, rows)?);
                }
                do_unpack(self.k.fastpack, world, &mut self.wq, self.nd, &srcs, group, mode, &[])?;
            } else {
                for (i, mi) in self.insts.iter_mut().enumerate() {
                    let lo = (i * group).min(n);
                    let hi = ((i + 1) * group).min(n);
                    for c in [0usize, 2] {
                        if need[c] {
                            let dst = &mut self.stage[c][lo * WIDTH[c]..hi * WIDTH[c]];
                            mi.mem.read(&mi.store, mi.cols[c].1 as usize, as_bytes_mut(dst))?;
                        }
                    }
                }
                let st = &mut self.stage;
                let sink = Sink {
                    pos: st[0].as_mut_ptr(),
                    vel: st[1].as_mut_ptr(),
                    health: st[2].as_mut_ptr(),
                    target: st[3].as_mut_ptr(),
                    rows: n,
                    soa_n: 0,
                };
                do_unpack(self.k.fastpack, world, &mut self.wq, self.nd, &[sink], n.max(1), mode, &[])?;
            }
        }
        if self.nd.cmds {
            apply_cmds(world, &self.ents, &cmds);
        }
        self.crossings = crossings;
        Ok(())
    }
    fn crossings(&self) -> u64 {
        self.crossings
    }
    fn call_time(&self) -> Duration {
        self.tcall
    }
    fn mem(&self) -> MemInfo {
        MemInfo {
            guest_linear: self.insts.iter().map(|m| m.store.data().lim.mem_bytes).sum(),
            host_staging: self.stage.iter().map(|v| v.capacity() * 4).sum(),
            code: self.code,
        }
    }
}

fn as_bytes(v: &[u32]) -> &[u8] {
    // SAFETY: u32 has no padding; u8 alignment is 1.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), v.len() * 4) }
}
fn as_bytes_mut(v: &mut [u32]) -> &mut [u8] {
    // SAFETY: as above; every bit pattern is a valid u32.
    unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr().cast(), v.len() * 4) }
}

// ------------------------------------------ designs C, Csoa, C2, D, D2 (builtin)

pub struct BuiltinRunner {
    w: W,
    d: Design,
    k: Knobs,
    nd: Need,
    group: usize,
    stores: Vec<Store<BState>>,
    funcs: Vec<CRun>,
    rq: QueryState<RQ>,
    wq: QueryState<WQ>,
    dq: QueryState<(Entity, &'static mut Transform, Option<&'static Vel>, Option<&'static mut Health>)>,
    ents: Vec<Entity>,
    stage: [Vec<u32>; 4],
    dirty: Vec<u8>,
    cmdbuf: Vec<u32>,
    pub cold: Cold,
    code: usize,
    tcall: Duration,
    layout: Option<Layout>,
}

/// Store data: the builtin header first, then host-only fields.
#[repr(C)]
pub struct BState {
    pub b: BuiltinState,
    pub lim: Lim,
}
const _: () = assert!(offset_of!(BState, b) == 0);

impl BuiltinRunner {
    pub fn new(world: &mut World, w: W, d: Design, scripts: usize, k: &Knobs) -> Result<Self> {
        let engine = k.engine(scripts as u32)?;
        let layout = match d {
            _ if !k.fixed_layout => None,
            Design::C | Design::C2 => Some(Layout { stride: [12, 12, 4, 4], offs: [[0, 4, 8, 0], [0, 4, 8, 0], [0; 4], [0; 4]] }),
            Design::D | Design::D2 => {
                let t = offset_of!(Transform, translation) as u8;
                Some(Layout {
                    stride: [std::mem::size_of::<Transform>() as u16, 12, 4, 4],
                    offs: [[t, t + 4, t + 8, t], [0, 4, 8, 0], [0; 4], [0; 4]],
                })
            }
            _ => None,
        };
        let opts = BuiltinOpts { validate_and_dirty: matches!(d, Design::C2 | Design::D2), fixed: layout };
        let (comp, compile, code) = wasm::compile_builtin_component(&engine, opts)?;
        let linker = wasmtime::component::Linker::<BState>::new(&engine);
        let pre = linker.instantiate_pre(&comp)?;
        let mut stores = Vec::new();
        let mut funcs = Vec::new();
        let t = Instant::now();
        for _ in 0..scripts {
            let mut st = Store::new(&engine, BState { b: BuiltinState { h: Default::default() }, lim: Lim::default() });
            if k.limiter {
                st.limiter(|s| &mut s.lim);
            }
            wasm::arm(&mut st, k);
            let inst = pre.instantiate(&mut st)?;
            funcs.push(CRun::get(&inst, &mut st, w, export_name(w, d))?);
            stores.push(st);
        }
        let inst_t = t.elapsed() / scripts.max(1) as u32;
        let n = rows_of(world, w, scripts);
        Ok(Self {
            w,
            d,
            k: k.clone(),
            nd: need(w, d),
            group: (n / scripts.max(1)).max(1),
            stores,
            funcs,
            rq: world.query(),
            wq: world.query(),
            dq: world.query(),
            ents: Vec::new(),
            stage: Default::default(),
            dirty: Vec::new(),
            cmdbuf: Vec::new(),
            cold: Cold { compile, instantiate_per: inst_t, first_frame: Duration::ZERO },
            code,
            tcall: Duration::ZERO,
            layout,
        })
    }

    fn call_all(&mut self, frame: u32, mut setup: impl FnMut(usize, &mut BState) -> usize) -> Result<Vec<[u32; 5]>> {
        let mut cmds = Vec::new();
        for (i, (st, f)) in self.stores.iter_mut().zip(&self.funcs).enumerate() {
            let rows = setup(i, st.data_mut());
            if rows == 0 && self.w != W::W8 {
                continue;
            }
            wasm::arm(st, &self.k);
            let t0 = Instant::now();
            let r = f.call(&mut *st, frame);
            self.tcall += t0.elapsed();
            let h = &mut st.data_mut().b.h;
            let ncmd = h.cmd_len as usize;
            h.clear();
            r?;
            if self.nd.cmds {
                cmds.extend(self.cmdbuf[..ncmd * 5].chunks_exact(5).map(|c| [c[0], c[1], c[2], c[3], c[4]]));
            }
        }
        Ok(cmds)
    }
}

impl Runner for BuiltinRunner {
    fn frame(&mut self, world: &mut World, frame: u32) -> Result<()> {
        let need = [self.nd.pos, self.nd.vel, self.nd.health, self.nd.target];
        let group = self.group;
        let cmd_cap = if self.nd.cmds { 64 + dense_len(world, &mut self.rq) / 10 } else { 0 };
        self.cmdbuf.resize(cmd_cap * 5, 0);
        self.tcall = Duration::ZERO;
        let cmd_ptr = self.cmdbuf.as_mut_ptr() as u64;
        let validated = matches!(self.d, Design::C2 | Design::D2);

        if self.w == W::W8 {
            self.call_all(frame, |_, _| 0)?;
            return Ok(());
        }

        if matches!(self.d, Design::C | Design::CSoa | Design::C2) {
            let n = dense_len(world, &mut self.rq);
            let soa = self.d == Design::CSoa;
            for c in 0..4 {
                if need[c] {
                    self.stage[c].resize(n * WIDTH[c], 0);
                }
            }
            if validated {
                self.dirty.clear();
                self.dirty.resize(n, 0);
            }
            let st = &mut self.stage;
            let sink = Sink {
                pos: st[0].as_mut_ptr(),
                vel: st[1].as_mut_ptr(),
                health: st[2].as_mut_ptr(),
                target: st[3].as_mut_ptr(),
                rows: n,
                soa_n: if soa { n } else { 0 },
            };
            do_pack(self.k.fastpack, world, &mut self.rq, self.nd, &mut self.ents, &[sink], n.max(1))?;
            let nd = self.nd;
            let stage_ptrs: [*mut u32; 4] = [st[0].as_mut_ptr(), st[1].as_mut_ptr(), st[2].as_mut_ptr(), st[3].as_mut_ptr()];
            let dirty_ptr = self.dirty.as_mut_ptr();
            let layout = self.layout;
            let cmds = self.call_all(frame, |i, s| {
                let lo = (i * group).min(n);
                let hi = ((i + 1) * group).min(n);
                let rows = hi - lo;
                let h = &mut s.b.h;
                for c in 0..4 {
                    if !need[c] {
                        continue;
                    }
                    let wd = WIDTH[c];
                    let writable = (c == 0 && nd.pos_w) || c == 2;
                    let (base, stride, offs, len) = if soa && wd == 3 {
                        // SoA: field f of row r at (f*n + lo + r) * 4
                        let base = unsafe { stage_ptrs[c].add(lo) };
                        (base, 4, [0, 4 * n as u32, 8 * n as u32, 0], (3 * n - lo) * 4)
                    } else {
                        let base = unsafe { stage_ptrs[c].add(lo * wd) };
                        let o = if wd == 3 { [0, 4, 8, 0] } else { [0; FIELDS] };
                        (base, wd * 4, o, rows * wd * 4)
                    };
                    let dirty = if validated && (c == 0 || c == 2) {
                        // SAFETY: `dirty` has n entries; lo..hi is in range.
                        Some(unsafe { std::slice::from_raw_parts_mut(dirty_ptr.add(lo), rows) })
                    } else {
                        None
                    };
                    // SAFETY: staging buffers outlive the call and aren't
                    // touched by the host until `h.clear()`.
                    h.cols[c] = unsafe { ColDesc::set(base.cast(), len, writable, stride, rows, offs, dirty) };
                }
                h.cmd_ptr = cmd_ptr;
                h.cmd_cap_bytes = cmd_cap as u64 * CMD_SIZE;
                if let Some(l) = layout {
                    for c in 0..4 {
                        l.check(c, &h.cols[c]);
                    }
                }
                rows
            })?;
            let st = &mut self.stage;
            let sink = Sink {
                pos: st[0].as_mut_ptr(),
                vel: st[1].as_mut_ptr(),
                health: st[2].as_mut_ptr(),
                target: st[3].as_mut_ptr(),
                rows: n,
                soa_n: if soa { n } else { 0 },
            };
            let mode = if validated { Mode::Dirty } else { Mode::All };
            do_unpack(self.k.fastpack, world, &mut self.wq, self.nd, &[sink], n.max(1), mode, &[self.dirty.as_mut_ptr()])?;
            if self.nd.cmds {
                apply_cmds(world, &self.ents, &cmds);
            }
            return Ok(());
        }

        // ---- D / D2: point the builtin straight at Bevy's table columns.
        // Targets still need resolving (entity handles are always validated
        // by the host), so W4 stages only that column.
        if self.nd.target {
            self.stage[3].clear();
            let mut tq = world.query::<(Entity, &Target)>();
            let mut table = None;
            for (i, (e, tg)) in tq.iter(world).enumerate() {
                if i == 0 {
                    table = world.entities().get_spawned(e).ok().map(|l| l.table_id);
                }
                self.stage[3].push(target_row(world, table, tg.0));
            }
        }
        let tgt_ptr = self.stage[3].as_mut_ptr();
        let tgt_len = self.stage[3].len();
        let t_off = offset_of!(Transform, translation) as u32;
        let t_size = std::mem::size_of::<Transform>();
        let nd = self.nd;
        let mut chunk_ents: Vec<Entity> = Vec::new();
        let mut cmds_all = Vec::new();
        let mut row0 = 0usize;
        // Split borrows: the query iterator borrows `world` and `self.dq`.
        let dq = &mut self.dq;
        let iter = dq.contiguous_iter_mut(world).map_err(|e| anyhow!("{e:?}"))?;
        let chunks: Vec<_> = iter.collect();
        for (ents, tr, vel, health) in chunks {
            let mut tr = tr;
            let mut health = health;
            let n = ents.len();
            chunk_ents.clear();
            chunk_ents.extend_from_slice(ents);
            if validated {
                self.dirty.clear();
                self.dirty.resize(n, 0);
            }
            let tslice = tr.bypass_change_detection();
            let tptr = tslice.as_mut_ptr() as *mut u8;
            let vptr = vel.map(|v| v.as_ptr() as *const u8);
            let hptr = health.as_mut().map(|h| h.bypass_change_detection().as_mut_ptr() as *mut u8);
            let dirty_ptr = self.dirty.as_mut_ptr();
            let cmdbuf_ptr = cmd_ptr;
            // Call every script whose group overlaps this chunk.
            let cmds = {
                let stores = &mut self.stores;
                let layout = self.layout;
                let tcall = &mut self.tcall;
                let funcs = &self.funcs;
                let k = &self.k;
                let w = self.w;
                let mut out = Vec::new();
                        for (i, (st, f)) in stores.iter_mut().zip(funcs).enumerate() {
                    let glo = i * group;
                    let ghi = (i + 1) * group;
                    let lo = glo.max(row0).saturating_sub(row0).min(n);
                    let hi = ghi.min(row0 + n).saturating_sub(row0).min(n);
                    if hi <= lo {
                        continue;
                    }
                    let rows = hi - lo;
                    let h = &mut st.data_mut().b.h;
                    // SAFETY: slices come from the contiguous query, which
                    // holds the world borrow for the whole chunk; nothing
                    // else touches them until `h.clear()`.
                    unsafe {
                        h.cols[0] = ColDesc::set(
                            tptr.add(lo * t_size),
                            rows * t_size,
                            nd.pos_w,
                            t_size,
                            rows,
                            [t_off, t_off + 4, t_off + 8, t_off],
                            if validated { Some(std::slice::from_raw_parts_mut(dirty_ptr.add(lo), rows)) } else { None },
                        );
                        if let (true, Some(v)) = (nd.vel, vptr) {
                            h.cols[1] = ColDesc::set(v.add(lo * 12), rows * 12, false, 12, rows, [0, 4, 8, 0], None);
                        }
                        if let (true, Some(hp)) = (nd.health, hptr) {
                            h.cols[2] = ColDesc::set(
                                hp.add(lo * 4),
                                rows * 4,
                                true,
                                4,
                                rows,
                                [0; FIELDS],
                                if validated { Some(std::slice::from_raw_parts_mut(dirty_ptr.add(lo), rows)) } else { None },
                            );
                        }
                        if nd.target {
                            // Targets index rows of this chunk; single table.
                            let base = tgt_ptr.add(row0 + lo) as *const u8;
                            let r = rows.min(tgt_len.saturating_sub(row0 + lo));
                            h.cols[3] = ColDesc::set(base, r * 4, false, 4, r, [0; FIELDS], None);
                        }
                    }
                    h.cmd_ptr = cmdbuf_ptr;
                    h.cmd_cap_bytes = cmd_cap as u64 * CMD_SIZE;
                    if let Some(l) = layout {
                        for c in 0..4 {
                            l.check(c, &h.cols[c]);
                        }
                    }
                    wasm::arm(st, k);
                    let t0 = Instant::now();
                    let r = f.call(&mut *st, frame);
                    *tcall += t0.elapsed();
                    let h = &mut st.data_mut().b.h;
                    let ncmd = h.cmd_len as usize;
                    h.clear();
                    r?;
                    if nd.cmds {
                        // SAFETY: the builtin wrote at most cmd_cap records.
                        let cb = unsafe { std::slice::from_raw_parts(cmdbuf_ptr as *const u32, ncmd * 5) };
                        out.extend(cb.chunks_exact(5).map(|c| [c[0], c[1], c[2], c[3], c[4]]));
                    }
                }
                        out
            };
            // Change detection.
            if nd.pos_w {
                if validated {
                    let this = tr.this_run_tick();
                    let ticks = tr.changed_ticks_slice_mut();
                    for (t, d) in ticks.iter_mut().zip(&self.dirty) {
                        if *d != 0 {
                            *t = this;
                        }
                    }
                } else {
                    tr.mark_all_as_changed();
                }
            }
            if nd.health
                && let Some(h) = health.as_mut()
            {
                h.mark_all_as_changed();
            }
            if nd.cmds {
                for c in &cmds {
                    // Rows are chunk-local; translate to global.
                    let mut c = *c;
                    if c[0] == 1 {
                        c[1] += row0 as u32;
                    }
                    cmds_all.push(c);
                }
            }
            self.ents.clear();
            self.ents.extend_from_slice(&chunk_ents);
            row0 += n;
        }
        if nd.cmds {
            let ents: Vec<Entity> = world.query_filtered::<Entity, With<Transform>>().iter(world).collect();
            apply_cmds(world, &ents, &cmds_all);
        }
        Ok(())
    }
    fn crossings(&self) -> u64 {
        self.stores.len() as u64
    }
    fn call_time(&self) -> Duration {
        self.tcall
    }
    fn mem(&self) -> MemInfo {
        MemInfo {
            guest_linear: self.stores.iter().map(|s| s.data().lim.mem_bytes).sum(),
            host_staging: self.stage.iter().map(|v| v.capacity() * 4).sum::<usize>() + self.dirty.capacity() + self.cmdbuf.capacity() * 4,
            code: self.code,
        }
    }
}

pub fn make_runner(world: &mut World, w: W, d: Design, scripts: usize, k: &Knobs) -> Result<(Box<dyn Runner>, Cold)> {
    Ok(match d {
        Design::Native => (Box::new(Native::new(world, w, scripts)), Cold::default()),
        Design::A => {
            let r = ARunner::new(world, w, scripts, k)?;
            let c = r.cold;
            (Box::new(r), c)
        }
        Design::B | Design::B2 | Design::B2Neq | Design::E => {
            let r = MemRunner::new(world, w, d, scripts, k)?;
            let c = r.cold;
            (Box::new(r), c)
        }
        Design::C | Design::CSoa | Design::C2 | Design::D | Design::D2 => {
            let r = BuiltinRunner::new(world, w, d, scripts, k)?;
            let c = r.cold;
            (Box::new(r), c)
        }
    })
}

/// Downstream consumer used to measure the cost of change detection: counts
/// `Changed<Transform>` (as transform propagation would).
pub fn changed_count(world: &mut World, q: &mut QueryState<&'static Transform, Changed<Transform>>) -> usize {
    q.iter(world).count()
}
