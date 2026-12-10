//! Host side of the UGC scripting prototype (design B2 + E, /RESULTS.md).
//!
//! [`UgcScriptingPlugin`] turns each `#[system]` a script exports into a real
//! Bevy system built with `SystemParamBuilder`, so the scheduler sees each
//! script system's true component access and runs scripts in parallel with
//! engine systems where it can.
//!
//! Per run, for each query: the host collects matching entities, asks the
//! guest for room (`ugc_prepare`), validates every pointer it got back, copies
//! components in (engine components through a converter, script components as
//! raw bytes), runs the guest under an epoch deadline, then copies back only
//! rows the guest marked dirty, validating engine components. Structural
//! changes come back as a byte stream, parsed and checked on the host and
//! applied at the next sync point.
//!
//! The host never forms a Rust reference into guest memory and never reads
//! guest memory outside a bounds-checked range, so a hostile guest can only
//! corrupt its own memory or have its writes rejected.

pub mod cmds;
mod direct;
pub mod meta;

use std::alloc::Layout;
use std::cell::UnsafeCell;
use std::collections::{HashMap, HashSet};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, anyhow, ensure};
use bevy_app::{App, First, Plugin, Update};
use bevy_ecs::component::{ComponentCloneBehavior, ComponentDescriptor, ComponentId, Mutable, StorageType};
use bevy_ecs::prelude::{Commands, Component, Entity, IntoScheduleConfigs, Query, Res, ResMut, Resource, Schedules, SystemSet, World};
use bevy_ecs::ptr::{OwningPtr, Ptr};
use bevy_ecs::query::{QueryBuilder, QueryState};
use bevy_ecs::system::{ParamBuilder, QueryParamBuilder, SystemChangeTick, SystemParamBuilder};
use bevy_ecs::change_detection::Tick;
use bevy_ecs::storage::{TableId, TableRow};
use bevy_ecs::system::{SystemAccess, SystemMeta as BevySystemMeta, SystemParam, SystemParamValidationError};
use bevy_ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy_ecs::world::{EntityWorldMut, FilteredEntityMut};
use bevy_math::{Quat, Vec3};
use bevy_time::Time;
use bevy_transform::components::Transform;
use wasmtime::{Config, Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

use crate::cmds::Cmd;
use crate::meta::{Kind, SystemMeta, Verb};

// ---------------------------------------------------------------------------
// Configuration and public types
// ---------------------------------------------------------------------------

/// Limits and budgets. Defaults are what the safety tests use.
#[derive(Clone, Debug)]
pub struct UgcConfig {
    /// How often the epoch ticker thread advances the engine epoch.
    pub epoch_tick: Duration,
    /// Epoch ticks one system run may take before it traps.
    pub run_budget_ticks: u64,
    /// Epoch ticks loading (instantiate + metadata) may take.
    pub load_budget_ticks: u64,
    pub max_memory_bytes: usize,
    pub max_wasm_stack: usize,
    /// Rows staged per query per run; more are left out (and counted).
    pub max_rows_per_query: usize,
    pub max_cmd_bytes: usize,
    pub max_cmds_per_run: usize,
    /// Live entities a script may have spawned.
    pub max_spawned_per_script: usize,
    pub max_msgs_per_channel_frame: usize,
    /// Engine bounds for `Transform` writes.
    pub max_abs_translation: f32,
    pub max_abs_scale: f32,
    /// Stage through Bevy's table columns directly (one column lookup per
    /// table run) instead of `FilteredEntityMut::get_by_id` per entity.
    /// Queries touching sparse-set components always use the per-entity path.
    pub table_staging: bool,
    /// Keep each query's staged rows in guest memory between runs and copy
    /// only rows whose change tick moved (or whose entity changed) since the
    /// last staging. Requires table staging. Relies on Bevy change detection:
    /// a write made with `bypass_change_detection` is not seen by scripts
    /// until that row changes again.
    pub delta_staging: bool,
}

impl Default for UgcConfig {
    fn default() -> Self {
        UgcConfig {
            epoch_tick: Duration::from_millis(1),
            run_budget_ticks: 20,
            load_budget_ticks: 500,
            max_memory_bytes: 32 << 20,
            max_wasm_stack: 256 << 10,
            max_rows_per_query: 1 << 20,
            max_cmd_bytes: 1 << 20,
            max_cmds_per_run: 4096,
            max_spawned_per_script: 10_000,
            max_msgs_per_channel_frame: 4096,
            max_abs_translation: 1.0e7,
            max_abs_scale: 1.0e4,
            table_staging: true,
            delta_staging: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ScriptId(pub u32);

/// Marks entities a script spawned; only the owner may despawn them or
/// add/remove engine components on them.
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScriptOwned(pub ScriptId);

/// Every script system runs in this set (in `Update`).
#[derive(SystemSet, Clone, PartialEq, Eq, Hash, Debug)]
pub struct UgcSet;

#[derive(SystemSet, Clone, PartialEq, Eq, Hash, Debug)]
struct UgcSystemSet(ScriptId, usize);

/// What a script has done and had refused. Cheap to read from tests and
/// from game UI.
#[derive(Clone, Debug, Default)]
pub struct ScriptStatus {
    pub name: String,
    pub systems: Vec<String>,
    /// Set when the script trapped or broke the ABI; it no longer runs.
    pub disabled: Option<String>,
    pub runs: u64,
    pub rejected_writes: u64,
    pub rejected_cmds: u64,
    pub truncated_rows: u64,
    pub dropped_msgs: u64,
    pub spawned_alive: usize,
    pub last_error: Option<String>,
    /// Cumulative wall time per phase, in nanoseconds: collecting matching
    /// entities, packing them into guest memory, the guest call, writing
    /// dirty rows back, and reading/queueing commands.
    pub ns_collect: u64,
    pub ns_pack: u64,
    pub ns_guest: u64,
    pub ns_writeback: u64,
    pub ns_commands: u64,
}

/// A component type defined by the engine that scripts may read and write.
/// `read` is the validation point: whatever it returns is what lands in the
/// ECS, and `None` rejects the write.
pub trait UgcEngineComponent: Component<Mutability = Mutable> + Sized {
    const NAME: &'static str;
    const SIZE: usize;
    const ALIGN: usize;
    fn write(&self, out: &mut [u8]);
    /// Decode and validate. The flag is true when `write` of the result
    /// gives back exactly `bytes`, false when `read` adjusted the value (for
    /// example renormalized a quaternion); the host then refreshes the
    /// guest's staged copy.
    fn read(bytes: &[u8], cfg: &UgcConfig) -> Option<(Self, bool)>;
    /// D2 only. Byte offsets in `Self` of the guest mirror's 4-byte words,
    /// in order; unused slots must still name an initialized word. `None`
    /// keeps the component off the direct path.
    fn direct_words() -> Option<[u32; 16]> {
        None
    }
    /// D2 only: the guest wrote this value in place (every word a finite
    /// f32; the builtin enforces that). Repair it to satisfy `read`'s
    /// invariants. Returns true if anything changed.
    fn fix(&mut self, _cfg: &UgcConfig) -> bool {
        false
    }
}

/// Non-finite to 0 (defensive; the D2 builtin already rejects them).
fn fin(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

fn f32s<const N: usize>(b: &[u8]) -> [f32; N] {
    let b = &b[..N * 4];
    if cfg!(target_endian = "little") {
        // SAFETY: `b` has exactly N*4 bytes; any bit pattern is a valid f32.
        unsafe { std::ptr::read_unaligned(b.as_ptr().cast::<[f32; N]>()) }
    } else {
        std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
    }
}

fn put_f32s<const N: usize>(out: &mut [u8], v: &[f32; N]) {
    let out = &mut out[..N * 4];
    if cfg!(target_endian = "little") {
        // SAFETY: `out` has exactly N*4 bytes.
        unsafe { std::ptr::write_unaligned(out.as_mut_ptr().cast::<[f32; N]>(), *v) };
        return;
    }
    for (i, x) in v.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}

impl UgcEngineComponent for Transform {
    fn direct_words() -> Option<[u32; 16]> {
        Some(direct::transform_words())
    }
    fn fix(&mut self, cfg: &UgcConfig) -> bool {
        let (lt, ls) = (cfg.max_abs_translation, cfg.max_abs_scale);
        let clamp = |v: Vec3, l: f32| {
            let c = Vec3::new(fin(v.x).clamp(-l, l), fin(v.y).clamp(-l, l), fin(v.z).clamp(-l, l));
            (c, c.to_array().map(f32::to_bits) != v.to_array().map(f32::to_bits))
        };
        let (t, ct) = clamp(self.translation, lt);
        let (s, cs) = clamp(self.scale, ls);
        let q = self.rotation;
        let len2 = q.length_squared();
        let (r, cr) = if !(1e-6..=1e6).contains(&len2) {
            (Quat::IDENTITY, true)
        } else if (len2 - 1.0).abs() > 1e-5 {
            (q / len2.sqrt(), true)
        } else {
            (q, false)
        };
        *self = Transform { translation: t, rotation: r, scale: s };
        ct | cs | cr
    }
    const NAME: &'static str = "Transform";
    const SIZE: usize = 40;
    const ALIGN: usize = 4;
    fn write(&self, out: &mut [u8]) {
        let (t, r, s) = (self.translation, self.rotation, self.scale);
        put_f32s(out, &[t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z]);
    }
    #[inline]
    fn read(b: &[u8], cfg: &UgcConfig) -> Option<(Self, bool)> {
        let v: [f32; 10] = f32s(b);
        // Range checks on raw bits: for non-negative floats the bit pattern
        // orders like the value, and NaN and infinities sort above every
        // finite limit. So `bits & 0x7fff_ffff <= lim.to_bits()` is
        // "finite and |x| <= lim" in one integer compare, and the ten of
        // them vectorize. Rotation components are capped at 1e3, implied by
        // len2 <= 1e6, which is still checked below.
        let (lt, ls, lr) = (
            cfg.max_abs_translation.abs().min(f32::MAX).to_bits(),
            cfg.max_abs_scale.abs().min(f32::MAX).to_bits(),
            1.0e3f32.to_bits(),
        );
        let lim = [lt, lt, lt, lr, lr, lr, lr, ls, ls, ls];
        let mut bad = 0u32;
        for i in 0..10 {
            bad |= ((v[i].to_bits() & 0x7fff_ffff) > lim[i]) as u32;
        }
        let len2 = v[3] * v[3] + v[4] * v[4] + v[5] * v[5] + v[6] * v[6];
        if (bad != 0) | !(len2 >= 1e-6) | (len2 > 1e6) {
            return None;
        }
        let q = Quat::from_xyzw(v[3], v[4], v[5], v[6]);
        let t = Vec3::new(v[0], v[1], v[2]);
        let s = Vec3::new(v[7], v[8], v[9]);
        // Renormalize only when needed: dividing an already-unit quaternion
        // by its length would perturb its bits on every write-back.
        if (len2 - 1.0).abs() > 1e-5 {
            Some((Transform { translation: t, rotation: q / len2.sqrt(), scale: s }, false))
        } else {
            Some((Transform { translation: t, rotation: q, scale: s }, true))
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct EngineEntry {
    id: ComponentId,
    size: usize,
    align: usize,
    pack: fn(Ptr<'_>, &mut [u8]),
    unpack: fn(&mut FilteredEntityMut, ComponentId, &[u8], &UgcConfig) -> bool,
    /// Per-table-run copy in (see `pack_run_t`).
    pack_run: unsafe fn(*const u8, usize, &mut [u8]),
    /// Per-table-run validated write-back (see `unpack_run_t`).
    unpack_run: unsafe fn(*mut u8, &[UnsafeCell<Tick>], &[u8], &mut [u8], Tick, &UgcConfig) -> (u64, u64),
    insert: fn(&mut EntityWorldMut, &[u8], &UgcConfig) -> bool,
    remove: fn(&mut EntityWorldMut),
    /// D2: word offsets (see `UgcEngineComponent::direct_words`).
    direct_words: Option<[u32; 16]>,
    /// D2: repair dirty rows in place and stamp their ticks; (written, repaired).
    fix_run: unsafe fn(*mut u8, &[UnsafeCell<Tick>], &[u8], Tick, &UgcConfig) -> (u64, u64),
}

fn pack_t<T: UgcEngineComponent>(p: Ptr<'_>, out: &mut [u8]) {
    // SAFETY: `p` came from `get_by_id(T's id)`.
    unsafe { p.deref::<T>() }.write(out)
}
fn unpack_t<T: UgcEngineComponent>(e: &mut FilteredEntityMut, id: ComponentId, b: &[u8], cfg: &UgcConfig) -> bool {
    let Some((v, _)) = T::read(b, cfg) else { return false };
    let Some(m) = e.get_mut_by_id(id) else { return false };
    // SAFETY: `id` is T's component id.
    unsafe { *m.into_inner().deref_mut::<T>() = v };
    true
}
/// Copy `n` consecutive `T`s from a table column into guest bytes.
///
/// # Safety
/// `base` points at `n` consecutive live `T`s the caller may read.
unsafe fn pack_run_t<T: UgcEngineComponent>(base: *const u8, n: usize, out: &mut [u8]) {
    // SAFETY: caller contract.
    let src = unsafe { std::slice::from_raw_parts(base.cast::<T>(), n) };
    for (v, o) in src.iter().zip(out.chunks_exact_mut(T::SIZE)) {
        v.write(o);
    }
}

/// Validate and write back the dirty rows of a run of `T`s, stamping each
/// written row's change tick. Returns (written, rejected).
///
/// Afterwards the guest's bytes equal the column for every dirty row: a
/// rejected row gets the column's current value, an adjusted row the
/// adjusted value. Delta staging relies on that.
///
/// # Safety
/// `base` points at `dirty.len()` consecutive live `T`s the caller may
/// write, `ticks` are their change ticks, and no reference to them is live.
unsafe fn unpack_run_t<T: UgcEngineComponent>(
    base: *mut u8,
    ticks: &[UnsafeCell<Tick>],
    dirty: &[u8],
    src: &mut [u8],
    this: Tick,
    cfg: &UgcConfig,
) -> (u64, u64) {
    let dst = base.cast::<T>();
    let ticks = &ticks[..dirty.len()];
    let (mut w, mut rej) = (0, 0);
    for ((k, &d), b) in dirty.iter().enumerate().zip(src.chunks_exact_mut(T::SIZE)) {
        if d == 0 {
            continue;
        }
        // SAFETY (all blocks): caller contract; k < dirty.len() == ticks.len().
        match T::read(b, cfg) {
            Some((v, exact)) => {
                if !exact {
                    v.write(b);
                }
                unsafe {
                    *dst.add(k) = v;
                    *ticks.get_unchecked(k).get() = this;
                }
                w += 1;
            }
            None => {
                unsafe { (*dst.add(k)).write(b) };
                rej += 1;
            }
        }
    }
    (w, rej)
}

/// D2 write-back: the guest already wrote dirty rows in place. Repair each
/// and stamp its change tick.
///
/// # Safety
/// As for `unpack_run_t`.
unsafe fn fix_run_t<T: UgcEngineComponent>(
    base: *mut u8,
    ticks: &[UnsafeCell<Tick>],
    dirty: &[u8],
    this: Tick,
    cfg: &UgcConfig,
) -> (u64, u64) {
    let dst = base.cast::<T>();
    let ticks = &ticks[..dirty.len()];
    let (mut w, mut fixed) = (0, 0);
    for (k, &d) in dirty.iter().enumerate() {
        if d == 0 {
            continue;
        }
        // SAFETY: caller contract; k < dirty.len() == ticks.len().
        unsafe {
            fixed += (*dst.add(k)).fix(cfg) as u64;
            *ticks.get_unchecked(k).get() = this;
        }
        w += 1;
    }
    (w, fixed)
}

fn insert_t<T: UgcEngineComponent>(e: &mut EntityWorldMut, b: &[u8], cfg: &UgcConfig) -> bool {
    T::read(b, cfg).map(|(v, _)| e.insert(v)).is_some()
}
fn remove_t<T: UgcEngineComponent>(e: &mut EntityWorldMut) {
    e.remove::<T>();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ScriptComp {
    id: ComponentId,
    size: usize,
    align: usize,
}

/// Engine components exposed to scripts, and script components created so far.
#[derive(Resource, Default)]
pub struct UgcRegistry {
    engine: HashMap<String, EngineEntry>,
    script: HashMap<String, ScriptComp>,
}

/// Expose an engine component to scripts.
pub fn register_engine_component<T: UgcEngineComponent>(world: &mut World) {
    let id = world.register_component::<T>();
    let e = EngineEntry {
        id,
        size: T::SIZE,
        align: T::ALIGN,
        pack: pack_t::<T>,
        unpack: unpack_t::<T>,
        pack_run: pack_run_t::<T>,
        unpack_run: unpack_run_t::<T>,
        insert: insert_t::<T>,
        remove: remove_t::<T>,
        direct_words: T::direct_words(),
        fix_run: fix_run_t::<T>,
    };
    world.get_resource_or_init::<UgcRegistry>().engine.insert(T::NAME.to_owned(), e);
}

fn script_key(module: &str, name: &str) -> String {
    format!("script:{module}:{name}")
}

/// Find or create the Bevy component behind a script component.
fn script_component(world: &mut World, module: &str, name: &str, size: usize, align: usize) -> anyhow::Result<ScriptComp> {
    let key = script_key(module, name);
    if let Some(&c) = world.resource::<UgcRegistry>().script.get(&key) {
        ensure!(c.size == size && c.align == align, "{key} was declared as {}/{}, now {size}/{align}", c.size, c.align);
        return Ok(c);
    }
    let layout = Layout::from_size_align(size, align)?;
    // SAFETY: plain bytes: no drop, any bit pattern valid (guests can only
    // declare Pod types, and the host only ever copies bytes in and out).
    let desc = unsafe {
        ComponentDescriptor::new_with_layout(
            key.clone(),
            StorageType::Table,
            layout,
            None,
            true,
            false,
            ComponentCloneBehavior::Default,
            None,
        )
    };
    let id = world.register_component_with_descriptor(desc);
    let c = ScriptComp { id, size, align };
    world.resource_mut::<UgcRegistry>().script.insert(key, c);
    Ok(c)
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

struct Chan {
    size: usize,
    prev: Vec<u8>,
    cur: Vec<u8>,
    /// Sequence number of the first message in `prev`.
    prev_seq: u64,
    cur_seq: u64,
}

impl Chan {
    fn read_from(&self, cursor: u64, max: usize) -> (u64, Vec<&[u8]>, usize) {
        let mut parts = Vec::new();
        let mut n = 0usize;
        let mut at = cursor.max(self.prev_seq);
        for (base, buf) in [(self.prev_seq, &self.prev), (self.cur_seq, &self.cur)] {
            let count = (buf.len() / self.size) as u64;
            if at >= base + count || n >= max {
                continue;
            }
            let skip = (at.saturating_sub(base)) as usize;
            let take = ((count as usize) - skip).min(max - n);
            parts.push(&buf[skip * self.size..(skip + take) * self.size]);
            n += take;
            at = base + (skip + take) as u64;
        }
        (at, parts, n)
    }
}

/// Script message channels, namespaced per script. Writes land at the next
/// sync point; readers see each message once, for two frames.
#[derive(Resource, Default)]
pub struct UgcMessages {
    chans: HashMap<String, Chan>,
}

fn rotate_messages(mut bus: ResMut<UgcMessages>, mut frame: ResMut<UgcFrame>) {
    frame.0 = frame.0.wrapping_add(1);
    for c in bus.chans.values_mut() {
        c.prev_seq = c.cur_seq;
        c.cur_seq += (c.cur.len() / c.size) as u64;
        c.prev = std::mem::take(&mut c.cur);
    }
}

#[derive(Resource, Default)]
pub struct UgcFrame(pub u32);

// ---------------------------------------------------------------------------
// Engine and plugin
// ---------------------------------------------------------------------------

#[derive(Resource)]
pub struct UgcEngine {
    pub engine: Engine,
    /// For the D2 path: cross-module inlining on, so builtin calls inline
    /// into the guest. Kept separate so B2 code is compiled as before.
    engine_direct: Engine,
    pub config: UgcConfig,
    stop: Arc<AtomicBool>,
}

impl Drop for UgcEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl UgcEngine {
    pub fn new(config: UgcConfig) -> anyhow::Result<Self> {
        let mut c = Config::new();
        c.epoch_interruption(true);
        c.max_wasm_stack(config.max_wasm_stack);
        c.wasm_memory64(false);
        c.wasm_threads(false);
        let engine = Engine::new(&c)?;
        c.compiler_inlining(wasmtime::Inlining::Yes);
        let engine_direct = Engine::new(&c)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (e, ed, s, tick) = (engine.clone(), engine_direct.clone(), stop.clone(), config.epoch_tick);
        std::thread::Builder::new().name("ugc-epoch".into()).spawn(move || {
            while !s.load(Ordering::Relaxed) {
                std::thread::sleep(tick);
                e.increment_epoch();
                ed.increment_epoch();
            }
        })?;
        Ok(UgcEngine { engine, engine_direct, config, stop })
    }
}

#[derive(Default)]
pub struct UgcScriptingPlugin {
    pub config: UgcConfig,
}

impl Plugin for UgcScriptingPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(UgcEngine::new(self.config.clone()).expect("wasmtime engine"))
            .init_resource::<UgcRegistry>()
            .init_resource::<UgcScripts>()
            .init_resource::<UgcMessages>()
            .init_resource::<UgcFrame>()
            .add_systems(First, rotate_messages);
        register_engine_component::<Transform>(app.world_mut());
    }
}

// ---------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------

struct HostState {
    limits: StoreLimits,
}

enum Inst {
    Staged(StagedInst),
    Direct(direct::DirectInst),
}

enum RunFn {
    Staged(TypedFunc<(), ()>),
    Direct(direct::DirectRun),
}

struct StagedInst {
    store: Store<HostState>,
    memory: Memory,
    prepare: TypedFunc<(u32, u32), u32>,
    prepare_msgs: TypedFunc<(u32, u32), u32>,
    globals: TypedFunc<(), u32>,
    out: TypedFunc<(), u32>,
}

struct Script {
    status: Arc<Mutex<ScriptStatus>>,
}

/// Loaded scripts.
#[derive(Resource, Default)]
pub struct UgcScripts {
    scripts: Vec<Script>,
}

impl UgcScripts {
    pub fn status(&self, id: ScriptId) -> ScriptStatus {
        self.scripts[id.0 as usize].status.lock().unwrap().clone()
    }
    /// Stop running a script's systems (they stay in the schedule, inert).
    pub fn disable(&self, id: ScriptId, why: &str) {
        self.scripts[id.0 as usize].status.lock().unwrap().disabled.get_or_insert_with(|| why.to_owned());
    }
}

/// Bounds-checked range into guest memory.
fn range(mem_len: usize, ptr: u32, len: usize) -> Result<std::ops::Range<usize>, Fail> {
    let s = ptr as usize;
    let e = s.checked_add(len).ok_or(Fail::Abi("pointer overflow"))?;
    if e > mem_len {
        return Err(Fail::Abi("pointer out of bounds"));
    }
    Ok(s..e)
}

fn rd_u32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

#[derive(Debug)]
enum Fail {
    Trap(wasmtime::Error),
    Abi(&'static str),
}

impl From<wasmtime::Error> for Fail {
    fn from(e: wasmtime::Error) -> Self {
        Fail::Trap(e)
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Trap(e) => write!(f, "trap: {e:#}"),
            Fail::Abi(m) => write!(f, "ABI violation: {m}"),
        }
    }
}

#[derive(Clone)]
struct Col {
    id: ComponentId,
    /// Guest bytes per row.
    size: usize,
    /// Bevy's stride for this component in a table column.
    size_bevy: usize,
    writable: bool,
    /// Another query of the same system writes this component, so rows
    /// stamped with this system's last tick may differ from what this query
    /// staged.
    shared_write: bool,
    engine: Option<EngineEntry>,
    /// D2: byte offset in Bevy's layout of each guest word.
    doffs: [u32; 16],
}

struct QPlan {
    guest_id: u32,
    cols: Vec<Col>,
    changed: Vec<ComponentId>,
    has_writes: bool,
    /// Every term is table-stored: stage through columns directly.
    fast: bool,
    // per-run scratch
    /// Rows staged this run.
    n: usize,
    /// Per-entity path only: the staged entities, in guest row order.
    ents: Vec<Entity>,
    /// Write-back scratch: a copy of one run's dirty bytes.
    dirty_scratch: Vec<u8>,
    /// Delta staging: when and where the guest's copy was last staged.
    staged_tick: Option<Tick>,
    prev_ents_off: usize,
    prev_data_off: Vec<usize>,
    prev_runs: Vec<Run>,
    /// Fast path: the query's own matcher, used only to list matched tables.
    matcher: Option<QueryState<FilteredEntityMut<'static, 'static>>>,
    /// Fast path: staged rows as runs of consecutive table rows.
    runs: Vec<Run>,
    data_off: Vec<usize>,
    dirty_off: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Run {
    table: TableId,
    /// First table row.
    start: usize,
    len: usize,
    /// First guest row.
    row: usize,
}

/// Do the table's entities equal the guest's staged entity bits?
fn ents_match(ents: &[Entity], guest: &[u8]) -> bool {
    if cfg!(target_endian = "little") {
        // SAFETY: `Entity` is `repr(C, align(8))` with the layout of its
        // `to_bits` u64 on little-endian targets (bevy_ecs 0.20); checked by
        // `entity_repr_is_bits` below.
        let raw = unsafe { std::slice::from_raw_parts(ents.as_ptr().cast::<u8>(), ents.len() * 8) };
        return raw == guest;
    }
    ents.iter().zip(guest.chunks_exact(8)).all(|(e, g)| e.to_bits().to_le_bytes() == g)
}

/// Write entity bits for the guest.
fn write_ents(ents: &[Entity], guest: &mut [u8]) {
    if cfg!(target_endian = "little") {
        // SAFETY: as in `ents_match`.
        let raw = unsafe { std::slice::from_raw_parts(ents.as_ptr().cast::<u8>(), ents.len() * 8) };
        guest.copy_from_slice(raw);
        return;
    }
    for (e, g) in ents.iter().zip(guest.chunks_exact_mut(8)) {
        g.copy_from_slice(&e.to_bits().to_le_bytes());
    }
}

/// Call `f(first, len)` for each maximal segment of rows whose change tick
/// is newer than `since` (or equal to it, with `inclusive`), with ages taken
/// relative to `this` so the comparison survives tick wraparound.
fn changed_segments(ticks: &[UnsafeCell<Tick>], since: u32, this: u32, inclusive: bool, f: &mut impl FnMut(usize, usize)) {
    let window = this.wrapping_sub(since) + inclusive as u32;
    // SAFETY: plain tick reads; the caller holds access to the column.
    let changed = |t: &UnsafeCell<Tick>| this.wrapping_sub(unsafe { (*t.get()).get() }) < window;
    let mut open: Option<usize> = None;
    const C: usize = 32;
    let mut i = 0;
    while i < ticks.len() {
        let end = (i + C).min(ticks.len());
        let chunk = &ticks[i..end];
        // Fast skip: most rows usually did not change.
        if open.is_none() && !chunk.iter().fold(false, |a, t| a | changed(t)) {
            i = end;
            continue;
        }
        for (k, t) in chunk.iter().enumerate() {
            match (changed(t), open) {
                (true, None) => open = Some(i + k),
                (false, Some(a)) => {
                    f(a, i + k - a);
                    open = None;
                }
                _ => {}
            }
        }
        i = end;
    }
    if let Some(a) = open {
        f(a, ticks.len() - a);
    }
}

fn table_row(i: usize) -> TableRow {
    TableRow::new(nonmax::NonMaxU32::new(i as u32).expect("table row fits"))
}

struct RPlan {
    guest_id: u32,
    chan: String,
    size: usize,
    cursor: u64,
}

struct SysCtx {
    script: ScriptId,
    module: Arc<str>,
    inst: Arc<Mutex<Inst>>,
    status: Arc<Mutex<ScriptStatus>>,
    run: RunFn,
    queries: Vec<QPlan>,
    readers: Vec<RPlan>,
    writers: Arc<HashMap<String, usize>>,
    commands: bool,
    cfg: UgcConfig,
}

/// Load a script and add its systems to `Update` (in [`UgcSet`], chained in
/// export order). Anything wrong with the module is an error here, before a
/// single system runs.
pub fn load_script(world: &mut World, module: &str, wasm: &[u8]) -> anyhow::Result<ScriptId> {
    load_script_systems(world, module, wasm, None)
}

/// Like [`load_script`], but only adds the named systems (the rest are
/// still validated).
pub fn load_script_systems(world: &mut World, module: &str, wasm: &[u8], only: Option<&[&str]>) -> anyhow::Result<ScriptId> {
    ensure!(meta::valid_name(module), "bad script name {module:?}");
    let (engine, cfg) = {
        let e = world.resource::<UgcEngine>();
        (e.engine.clone(), e.config.clone())
    };
    let limits = StoreLimitsBuilder::new()
        .memory_size(cfg.max_memory_bytes)
        .memories(if direct::wants_direct(wasm) { 2 } else { 1 }) // direct: guest + builtin
        .tables(4)
        .table_elements(64 * 1024)
        .instances(if direct::wants_direct(wasm) { 16 } else { 1 })
        .build();
    if direct::wants_direct(wasm) {
        let engine = world.resource::<UgcEngine>().engine_direct.clone();
        let (component, names) = direct::componentize(wasm)?;
        let c = direct::compile(&engine, &component)?;
        let (mut store, inst) = direct::instantiate(&engine, &c, limits, cfg.load_budget_ticks)?;
        let abi = inst.get_typed_func::<(), (u32,)>(&mut store, "ugc-abi")?.call(&mut store, ())?.0;
        ensure!(abi == ugc_abi_version(), "script ABI {abi}, host supports {}", ugc_abi_version());
        let out = inst.get_typed_func::<(), (Vec<u8>,)>(&mut store, "ugc-out")?;
        let mut metas = Vec::new();
        for k in &names {
            let snake = k.replace('-', "_");
            ensure!(meta::valid_name(&snake), "bad system name {snake:?}");
            let f = inst.get_typed_func::<(), (Vec<u8>,)>(&mut store, &format!("ugc-meta-{k}"))?;
            let (text,) = f.call(&mut store, ())?;
            ensure!(text.len() <= meta::MAX_META_BYTES, "metadata for {snake} too large");
            let text = std::str::from_utf8(&text).context("metadata isn't UTF-8")?;
            let run = inst.get_typed_func::<(f64, f32, u32), ()>(&mut store, &format!("ugc-run-{k}"))?;
            metas.push((meta::parse(text, &snake)?, RunFn::Direct(run)));
        }
        let sys_names = names.iter().map(|k| k.replace('-', "_")).collect();
        return add_script(world, module, sys_names, Inst::Direct(direct::DirectInst { store, out }), metas, &cfg, only);
    }
    let m = Module::new(&engine, wasm).map_err(|e| anyhow!("compiling script: {e:#}"))?;
    let imports: Vec<String> = m.imports().map(|i| format!("{}::{}", i.module(), i.name())).collect();
    ensure!(imports.is_empty(), "scripts may not import anything, this one imports {imports:?}");
    let mut sys_names: Vec<String> = m
        .exports()
        .filter_map(|e| e.name().strip_prefix("ugc_meta_").map(str::to_owned))
        .collect();
    sys_names.sort_by_key(|n| m.exports().position(|e| e.name() == format!("ugc_meta_{n}")));
    ensure!(!sys_names.is_empty(), "script exports no systems");

    let mut store = Store::new(&engine, HostState { limits });
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(cfg.load_budget_ticks);
    let instance = Instance::new(&mut store, &m, &[]).map_err(|e| anyhow!("instantiating script: {e:#}"))?;
    let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| anyhow!("script exports no memory"))?;
    let abi = instance.get_typed_func::<(), u32>(&mut store, "ugc_abi")?.call(&mut store, ())?;
    ensure!(abi == ugc_abi_version(), "script ABI {abi}, host supports {}", ugc_abi_version());
    let prepare = instance.get_typed_func(&mut store, "ugc_prepare")?;
    let prepare_msgs = instance.get_typed_func(&mut store, "ugc_prepare_msgs")?;
    let globals = instance.get_typed_func(&mut store, "ugc_globals")?;
    let out = instance.get_typed_func(&mut store, "ugc_out")?;

    // Metadata for every system first, so a bad one fails the whole load.
    let mut metas = Vec::new();
    for name in &sys_names {
        ensure!(meta::valid_name(name), "bad system name {name:?}");
        let f = instance.get_typed_func::<(), u64>(&mut store, &format!("ugc_meta_{name}"))?;
        let packed = f.call(&mut store, ())?;
        let (ptr, len) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as usize);
        ensure!(len <= meta::MAX_META_BYTES, "metadata for {name} too large");
        let data = memory.data(&store);
        let r = range(data.len(), ptr, len).map_err(|e| anyhow!("{e}"))?;
        let text = std::str::from_utf8(&data[r]).context("metadata isn't UTF-8")?;
        let p = meta::parse(text, name)?;
        metas.push((p, RunFn::Staged(instance.get_typed_func::<(), ()>(&mut store, &format!("ugc_run_{name}"))?)));
    }
    let inst = Inst::Staged(StagedInst { store, memory, prepare, prepare_msgs, globals, out });
    add_script(world, module, sys_names, inst, metas, &cfg, only)
}

fn add_script(
    world: &mut World,
    module: &str,
    sys_names: Vec<String>,
    inst: Inst,
    metas: Vec<(SystemMeta, RunFn)>,
    cfg: &UgcConfig,
    only: Option<&[&str]>,
) -> anyhow::Result<ScriptId> {
    let cfg = cfg.clone();
    let id = ScriptId(world.resource::<UgcScripts>().scripts.len() as u32);
    let module: Arc<str> = module.into();
    let status = Arc::new(Mutex::new(ScriptStatus { name: module.to_string(), systems: sys_names.clone(), ..Default::default() }));
    let inst = Arc::new(Mutex::new(inst));

    let mut systems = Vec::new();
    for (meta, run) in metas {
        if only.is_some_and(|o| !o.contains(&meta.name.as_str())) {
            continue;
        }
        systems.push(build_system(world, id, &module, &inst, &status, &cfg, meta, run)?);
    }
    world.resource_mut::<UgcScripts>().scripts.push(Script { status });
    let mut schedules = world.resource_mut::<Schedules>();
    for (i, s) in systems.into_iter().enumerate() {
        let mut c = s.in_set(UgcSet).in_set(UgcSystemSet(id, i));
        if i > 0 {
            c = c.after(UgcSystemSet(id, i - 1));
        }
        schedules.add_systems(Update, c);
    }
    Ok(id)
}

pub fn ugc_abi_version() -> u32 {
    1
}

type BoxedQB = QueryParamBuilder<Box<dyn FnOnce(&mut QueryBuilder<FilteredEntityMut<'static, 'static>>)>>;

#[allow(clippy::too_many_arguments)]
fn build_system(
    world: &mut World,
    script: ScriptId,
    module: &Arc<str>,
    inst: &Arc<Mutex<Inst>>,
    status: &Arc<Mutex<ScriptStatus>>,
    cfg: &UgcConfig,
    meta: SystemMeta,
    run: RunFn,
) -> anyhow::Result<bevy_ecs::system::ScheduleSystem> {
    // Resolve every component and check access before touching the world's
    // schedule: Bevy panics on conflicting access, we return an error.
    let mut plans = Vec::new();
    let mut builders: Vec<BoxedQB> = Vec::new();
    let mut access: Vec<(HashSet<ComponentId>, HashSet<ComponentId>)> = Vec::new(); // (reads, writes)
    for q in &meta.queries {
        let mut cols = Vec::new();
        let (mut with, mut without, mut changed) = (vec![], vec![], vec![]);
        let (mut reads, mut writes) = (HashSet::new(), HashSet::new());
        for t in &q.terms {
            let (id, engine) = match t.comp.kind {
                Kind::Engine => {
                    let e = *world
                        .resource::<UgcRegistry>()
                        .engine
                        .get(&t.comp.name)
                        .ok_or_else(|| anyhow!("{}: no engine component {:?}", meta.name, t.comp.name))?;
                    ensure!(
                        e.size == t.comp.size && e.align == t.comp.align,
                        "{}: engine component {} is {}/{} bytes, script says {}/{}",
                        meta.name,
                        t.comp.name,
                        e.size,
                        e.align,
                        t.comp.size,
                        t.comp.align
                    );
                    (e.id, Some(e))
                }
                Kind::Script => (script_component(world, module, &t.comp.name, t.comp.size, t.comp.align)?.id, None),
            };
            match t.verb {
                Verb::Read | Verb::Write => {
                    let writable = t.verb == Verb::Write;
                    let size_bevy = world.components().get_info(id).map_or(0, |i| i.layout().size());
                    ensure!(engine.is_some() || size_bevy == t.comp.size, "{}: {} stride mismatch", meta.name, t.comp.name);
                    // D2 word map: engine components declare theirs; script
                    // components are plain bytes, word i at 4 * i.
                    let doffs = match engine {
                        Some(e) => e.direct_words.unwrap_or([0; 16]),
                        None => std::array::from_fn(|i| if 4 * i + 4 <= t.comp.size { 4 * i as u32 } else { 0 }),
                    };
                    cols.push(Col { id, size: t.comp.size, size_bevy, writable, shared_write: false, engine, doffs });
                    if writable { writes.insert(id) } else { reads.insert(id) };
                }
                Verb::With => with.push(id),
                Verb::Without => without.push(id),
                Verb::Changed => {
                    changed.push(id);
                    if !writes.contains(&id) {
                        reads.insert(id);
                    }
                }
            }
        }
        reads.retain(|c| !writes.contains(c));
        for (r2, w2) in &access {
            let clash = writes.iter().any(|c| r2.contains(c) || w2.contains(c)) || reads.iter().any(|c| w2.contains(c));
            ensure!(clash == false, "{}: two queries conflict (one writes a component the other reads or writes)", meta.name);
        }
        let (r, w) = (reads.clone(), writes.clone());
        let table = |id: &ComponentId| {
            world.components().get_info(*id).is_some_and(|i| i.storage_type() == StorageType::Table)
        };
        // Whole tables match only when every term is table-stored.
        let fast = cfg.table_staging
            && reads.iter().chain(&writes).chain(&with).chain(&without).all(table);
        let matcher = fast.then(|| {
            let mut b = QueryBuilder::<FilteredEntityMut<'static, 'static>>::new(world);
            for &c in &r {
                b.ref_id(c);
            }
            for &c in &w {
                b.mut_id(c);
            }
            for &c in &with {
                b.with_id(c);
            }
            for &c in &without {
                b.without_id(c);
            }
            b.build()
        });
        builders.push(QueryParamBuilder::new_box(move |b: &mut QueryBuilder<FilteredEntityMut<'static, 'static>>| {
            for &c in &r {
                b.ref_id(c);
            }
            for &c in &w {
                b.mut_id(c);
            }
            for &c in &with {
                b.with_id(c);
            }
            for &c in &without {
                b.without_id(c);
            }
        }));
        access.push((reads, writes));
        let has_writes = cols.iter().any(|c| c.writable);
        plans.push(QPlan {
            guest_id: q.guest_id,
            cols,
            changed,
            has_writes,
            fast,
            n: 0,
            ents: vec![],
            dirty_scratch: vec![],
            staged_tick: None,
            prev_ents_off: 0,
            prev_data_off: vec![],
            prev_runs: vec![],
            matcher,
            runs: vec![],
            data_off: vec![],
            dirty_off: vec![],
        });
    }

    // Delta staging: mark columns another query of this system also writes.
    let all_writes: Vec<HashSet<ComponentId>> = access.iter().map(|(_, w)| w.clone()).collect();
    for (qi, p) in plans.iter_mut().enumerate() {
        for c in &mut p.cols {
            c.shared_write = all_writes.iter().enumerate().any(|(qj, w)| qj != qi && w.contains(&c.id));
        }
    }

    let mut readers = Vec::new();
    let mut writers = HashMap::new();
    {
        let mut bus = world.resource_mut::<UgcMessages>();
        for (r, is_reader) in meta.readers.iter().map(|r| (r, true)).chain(meta.writers.iter().map(|w| (w, false))) {
            ensure!(r.size > 0, "{}: zero-sized message {}", meta.name, r.name);
            let key = format!("{module}:{}", r.name);
            let c = bus.chans.entry(key.clone()).or_insert_with(|| Chan { size: r.size, prev: vec![], cur: vec![], prev_seq: 0, cur_seq: 0 });
            ensure!(c.size == r.size, "{}: message {} declared with two sizes", meta.name, r.name);
            if is_reader {
                // Start at the current end: a new reader sees future messages only.
                let cursor = c.cur_seq + (c.cur.len() / c.size) as u64;
                readers.push(RPlan { guest_id: r.guest_id, chan: key, size: r.size, cursor });
            } else {
                writers.insert(r.name.clone(), r.size);
            }
        }
    }

    if matches!(run, RunFn::Direct(_)) {
        // What the D2 prototype supports; the rest stays on B2.
        ensure!(readers.is_empty(), "{}: message readers aren't supported on the direct path", meta.name);
        for p in &plans {
            ensure!(p.guest_id < 128, "{}: too many queries for the direct path", meta.name);
            ensure!(p.matcher.is_some(), "{}: the direct path needs table-stored components", meta.name);
            ensure!(p.changed.is_empty(), "{}: Changed filters aren't supported on the direct path", meta.name);
            for c in &p.cols {
                ensure!(c.size % 4 == 0 && c.size <= 64, "{}: direct components must be whole words, at most 16", meta.name);
                ensure!(
                    c.engine.is_none_or(|e| e.direct_words.is_some()),
                    "{}: an engine component has no direct layout",
                    meta.name
                );
            }
        }
    }
    let mut ctx = SysCtx {
        script,
        module: module.clone(),
        inst: inst.clone(),
        status: status.clone(),
        run,
        queries: plans,
        readers,
        writers: Arc::new(writers),
        commands: meta.commands,
        cfg: cfg.clone(),
    };
    let sys = (
        builders,
        ParamBuilder::of::<Option<Res<Time>>>(),
        ParamBuilder::of::<Res<UgcFrame>>(),
        ParamBuilder::of::<SystemChangeTick>(),
        ParamBuilder::of::<Res<UgcMessages>>(),
        ParamBuilder::of::<Commands>(),
        ParamBuilder::of::<UgcCells>(),
    )
        .build_state(world)
        .build_system(
            move |mut qs: Vec<Query<FilteredEntityMut>>,
                  time: Option<Res<Time>>,
                  frame: Res<UgcFrame>,
                  ticks: SystemChangeTick,
                  bus: Res<UgcMessages>,
                  mut commands: Commands,
                  cells: UgcCells| {
                ctx.run_once(&mut qs, time.as_deref(), frame.0, &ticks, &bus, &mut commands, cells);
            },
        )
        .with_name(format!("ugc:{module}:{}", meta.name));
    Ok(Box::new(sys))
}

impl SysCtx {
    fn run_once(
        &mut self,
        qs: &mut [Query<FilteredEntityMut>],
        time: Option<&Time>,
        frame: u32,
        ticks: &SystemChangeTick,
        bus: &UgcMessages,
        commands: &mut Commands,
        cells: UgcCells,
    ) {
        if self.status.lock().unwrap().disabled.is_some() {
            return;
        }
        let inst = self.inst.clone();
        let mut g = inst.lock().unwrap();
        let mut stats = RunStats::default();
        let r = match &mut *g {
            Inst::Staged(g) => self.stage_run_apply(g, qs, time, frame, ticks, bus, commands, cells, &mut stats),
            Inst::Direct(g) => self.direct_run_apply(g, time, frame, ticks, commands, cells, &mut stats),
        };
        let mut s = self.status.lock().unwrap();
        s.runs += 1;
        s.rejected_writes += stats.rejected_writes;
        s.rejected_cmds += stats.rejected_cmds;
        s.truncated_rows += stats.truncated_rows;
        s.ns_collect += stats.ns[0];
        s.ns_pack += stats.ns[1];
        s.ns_guest += stats.ns[2];
        s.ns_writeback += stats.ns[3];
        s.ns_commands += stats.ns[4];
        if let Err(e) = r {
            let msg = e.to_string();
            s.last_error = Some(msg.clone());
            s.disabled = Some(msg);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_run_apply(
        &mut self,
        g: &mut StagedInst,
        qs: &mut [Query<FilteredEntityMut>],
        time: Option<&Time>,
        frame: u32,
        ticks: &SystemChangeTick,
        bus: &UgcMessages,
        commands: &mut Commands,
        cells: UgcCells,
        stats: &mut RunStats,
    ) -> Result<(), Fail> {
        let StagedInst { store, memory, prepare, prepare_msgs, globals, out } = g;
        let RunFn::Staged(run) = &self.run else { unreachable!("staged instance with a direct run") };
        store.set_epoch_deadline(self.cfg.run_budget_ticks);

        // Globals.
        let gp = globals.call(&mut *store, ())?;
        {
            let data = memory.data_mut(&mut *store);
            let r = range(data.len(), gp, 16)?;
            let (el, dt) = time.map_or((0.0, 0.0), |t| (t.elapsed_secs_f64(), t.delta_secs()));
            data[r.start..r.start + 8].copy_from_slice(&el.to_le_bytes());
            data[r.start + 8..r.start + 12].copy_from_slice(&dt.to_le_bytes());
            data[r.start + 12..r.start + 16].copy_from_slice(&frame.to_le_bytes());
        }

        // Stage queries.
        let (last, this) = (ticks.last_run(), ticks.this_run());
        let lap = |t: &mut std::time::Instant| {
            let n = t.elapsed().as_nanos() as u64;
            *t = std::time::Instant::now();
            n
        };
        let mut clk = std::time::Instant::now();
        // SAFETY: see `UgcCells`: only columns this system's queries declared
        // are touched, for entities those queries matched.
        let tables = unsafe { &cells.0.storages().tables };
        let cap = self.cfg.max_rows_per_query;
        for (q, p) in qs.iter_mut().zip(self.queries.iter_mut()) {
            p.ents.clear();
            p.runs.clear();
            if let Some(m) = p.matcher.as_mut() {
                // Table path: runs of consecutive table rows; entity ids are
                // read from the tables when packing.
                m.update_archetypes_unsafe_world_cell(cells.0);
                let mut n = 0;
                for tid in m.matched_tables() {
                    let t = &tables[tid];
                    let len = t.entity_count() as usize;
                    if len == 0 {
                        continue;
                    }
                    if p.changed.is_empty() {
                        let take = len.min(cap - n);
                        stats.truncated_rows += (len - take) as u64;
                        if take > 0 {
                            p.runs.push(Run { table: tid, start: 0, len: take, row: n });
                            n += take;
                        }
                        continue;
                    }
                    // SAFETY: `len` is the column length; we hold read access.
                    let tick_cols: Vec<&[UnsafeCell<Tick>]> = p
                        .changed
                        .iter()
                        .map(|&c| unsafe { t.get_column(c).expect("table holds queried column").get_changed_ticks_slice(len) })
                        .collect();
                    let mut open: Option<Run> = None;
                    for row in 0..len {
                        // SAFETY: plain tick reads under read access.
                        let keep = tick_cols.iter().all(|tk| unsafe { (*tk[row].get()).is_newer_than(last, this) });
                        if keep && n < cap {
                            match open.as_mut() {
                                Some(r) => r.len += 1,
                                None => open = Some(Run { table: tid, start: row, len: 1, row: n }),
                            }
                            n += 1;
                        } else {
                            stats.truncated_rows += (keep as u64) & 1;
                            if let Some(r) = open.take() {
                                p.runs.push(r);
                            }
                        }
                    }
                    if let Some(r) = open.take() {
                        p.runs.push(r);
                    }
                }
                p.n = n;
            } else {
                for e in q.iter() {
                    if p.changed.iter().all(|&c| e.get_change_ticks_by_id(c).is_some_and(|t| t.is_changed(last, this))) {
                        if p.ents.len() == self.cfg.max_rows_per_query {
                            stats.truncated_rows += 1;
                            continue;
                        }
                        p.ents.push(e.id());
                    }
                }
                p.n = p.ents.len();
            }
            let n = p.n;
            stats.ns[0] += lap(&mut clk);
            let tp = prepare.call(&mut *store, (p.guest_id, n as u32))?;
            if tp == 0 {
                return Err(Fail::Abi("ugc_prepare refused"));
            }
            let data = memory.data_mut(&mut *store);
            let nc = p.cols.len();
            let tr = range(data.len(), tp, (3 + 2 * nc) * 4)?;
            let t = |i: usize| rd_u32(data, tr.start + 4 * i);
            if t(0) as usize != n || t(2) as usize != nc {
                return Err(Fail::Abi("ugc_prepare table doesn't match the query"));
            }
            let ents_off = range(data.len(), t(1), n * 8)?.start;
            p.data_off.clear();
            p.dirty_off.clear();
            for (i, c) in p.cols.iter().enumerate() {
                p.data_off.push(range(data.len(), t(3 + 2 * i), n * c.size)?.start);
                p.dirty_off.push(if c.writable { range(data.len(), t(4 + 2 * i), n)?.start } else { 0 });
            }
            if p.fast {
                // Delta staging: the guest still holds what we staged last
                // run (same layout, same runs), so only rows that changed
                // since then need copying. See `UgcConfig::delta_staging`.
                let delta_ok = self.cfg.delta_staging && p.changed.is_empty();
                let delta = delta_ok
                    && p.staged_tick.is_some_and(|st| this.get().wrapping_sub(st.get()) < 1 << 30)
                    && p.prev_ents_off == ents_off
                    && p.prev_data_off == p.data_off
                    && p.prev_runs == p.runs;
                let since = p.staged_tick.map_or(0, |t| t.get());
                for run in &p.runs {
                    let t = &tables[run.table];
                    let ents = &t.entities()[run.start..run.start + run.len];
                    let eo = ents_off + run.row * 8;
                    let gents = &mut data[eo..eo + run.len * 8];
                    let same_ents = delta && ents_match(ents, gents);
                    if !same_ents {
                        write_ents(ents, gents);
                    }
                    for (i, c) in p.cols.iter().enumerate() {
                        let col = t.get_column(c.id).expect("table holds queried column");
                        // SAFETY: `start` is a live row of this table.
                        let base = unsafe { col.get_data_unchecked(table_row(run.start)).as_ptr() };
                        let o = p.data_off[i] + run.row * c.size;
                        let dst = &mut data[o..o + run.len * c.size];
                        let mut copy = |a: usize, len: usize| {
                            let dst = &mut dst[a * c.size..(a + len) * c.size];
                            // SAFETY: rows start+a..start+a+len are live; read
                            // access held. A script component is `size`
                            // initialized bytes with stride `size`.
                            unsafe {
                                let base = base.add(a * c.size_bevy);
                                match c.engine {
                                    Some(en) => (en.pack_run)(base, len, dst),
                                    None => dst.copy_from_slice(std::slice::from_raw_parts(base, len * c.size)),
                                }
                            }
                        };
                        if !same_ents {
                            copy(0, run.len);
                            continue;
                        }
                        // SAFETY: the column has entity_count() rows.
                        let ticks = unsafe { col.get_changed_ticks_slice(t.entity_count() as usize) };
                        let ticks = &ticks[run.start..run.start + run.len];
                        // Rows this system wrote last run carry `since`; they
                        // are already in the guest unless another query of
                        // this system writes the same column.
                        changed_segments(ticks, since, this.get(), c.shared_write, &mut copy);
                    }
                }
                if delta_ok {
                    p.staged_tick = Some(this);
                    p.prev_ents_off = ents_off;
                    p.prev_data_off.clone_from(&p.data_off);
                    p.prev_runs.clone_from(&p.runs);
                }
                stats.ns[1] += lap(&mut clk);
                continue;
            }
            // Same iteration order as above; nothing changed in between.
            let mut row = 0;
            for e in q.iter() {
                if row == n {
                    break;
                }
                if e.id() != p.ents[row] {
                    continue;
                }
                let o = ents_off + row * 8;
                data[o..o + 8].copy_from_slice(&e.id().to_bits().to_le_bytes());
                for (i, c) in p.cols.iter().enumerate() {
                    let o = p.data_off[i] + row * c.size;
                    let dst = &mut data[o..o + c.size];
                    let src = e.get_by_id(c.id).expect("query grants access");
                    match c.engine {
                        Some(en) => (en.pack)(src, dst),
                        // SAFETY: a script component is `size` initialized bytes.
                        None => dst.copy_from_slice(unsafe { std::slice::from_raw_parts(src.as_ptr(), c.size) }),
                    }
                }
                row += 1;
            }
            stats.ns[1] += lap(&mut clk);
        }

        // Stage messages.
        for r in &mut self.readers {
            let (end, parts, n) = match bus.chans.get(&r.chan) {
                Some(c) => c.read_from(r.cursor, self.cfg.max_msgs_per_channel_frame),
                None => (r.cursor, vec![], 0),
            };
            let p = prepare_msgs.call(&mut *store, (r.guest_id, n as u32))?;
            if p == 0 {
                return Err(Fail::Abi("ugc_prepare_msgs refused"));
            }
            let data = memory.data_mut(&mut *store);
            let mut at = range(data.len(), p, n * r.size)?.start;
            for part in parts {
                data[at..at + part.len()].copy_from_slice(part);
                at += part.len();
            }
            r.cursor = end;
        }

        stats.ns[1] += lap(&mut clk);
        // Run. A trap here discards every write and command of this run.
        run.call(&mut *store, ())?;
        stats.ns[2] += lap(&mut clk);

        // Write back dirty rows.
        let data = memory.data_mut(&mut *store);
        for (q, p) in qs.iter_mut().zip(self.queries.iter_mut()) {
            if !p.has_writes || p.n == 0 {
                continue;
            }
            let n = p.n;
            if p.fast {
                for (i, c) in p.cols.iter().enumerate() {
                    if !c.writable {
                        continue;
                    }
                    for run in &p.runs {
                        let d0 = p.dirty_off[i] + run.row;
                        if !data[d0..d0 + run.len].iter().any(|&d| d != 0) {
                            continue;
                        }
                        let o = p.data_off[i] + run.row * c.size;
                        let dlen = run.len * c.size;
                        // A hostile guest may overlap its dirty bytes with
                        // the data they mark; only then copy them out.
                        let overlap = d0 < o + dlen && o < d0 + run.len;
                        if overlap {
                            p.dirty_scratch.clear();
                            p.dirty_scratch.extend_from_slice(&data[d0..d0 + run.len]);
                        }
                        let (dirty, src): (&[u8], &mut [u8]) = if overlap {
                            (&p.dirty_scratch[..], &mut data[o..o + dlen])
                        } else if d0 < o {
                            let (lo, hi) = data.split_at_mut(o);
                            (&lo[d0..d0 + run.len], &mut hi[..dlen])
                        } else {
                            let (lo, hi) = data.split_at_mut(d0);
                            (&hi[..run.len], &mut lo[o..o + dlen])
                        };
                        let t = &tables[run.table];
                        let col = t.get_column(c.id).expect("table holds queried column");
                        // SAFETY: `start` is a live row; this system holds write
                        // access to the column and no reference into it is live.
                        let base = unsafe { col.get_data_unchecked(table_row(run.start)).as_ptr().cast_mut() };
                        // SAFETY: the column has entity_count() rows.
                        let ticks = unsafe { col.get_changed_ticks_slice(t.entity_count() as usize) };
                        let ticks = &ticks[run.start..run.start + run.len];
                        let (written, rejected) = match c.engine {
                            // SAFETY: rows start..start+len are live engine Ts.
                            Some(en) => unsafe { (en.unpack_run)(base, ticks, dirty, src, this, &self.cfg) },
                            None => {
                                // Copy maximal segments of dirty rows at once.
                                let mut w = 0;
                                let mut k = 0;
                                while k < dirty.len() {
                                    if dirty[k] == 0 {
                                        k += 1;
                                        continue;
                                    }
                                    let a = k;
                                    while k < dirty.len() && dirty[k] != 0 {
                                        k += 1;
                                    }
                                    // SAFETY: script components are `size` plain
                                    // bytes with stride `size`; a..k < len.
                                    unsafe {
                                        std::ptr::copy_nonoverlapping(
                                            src.as_ptr().add(a * c.size),
                                            base.add(a * c.size),
                                            (k - a) * c.size,
                                        );
                                    }
                                    for tk in &ticks[a..k] {
                                        // SAFETY: write access held.
                                        unsafe { *tk.get() = this };
                                    }
                                    w += (k - a) as u64;
                                }
                                (w, 0)
                            }
                        };
                        stats.rejected_writes += rejected;
                        if written > 0 {
                            bump_summary(col, this);
                        }
                    }
                }
                continue;
            }
            let mut row = 0;
            for mut e in q.iter_mut() {
                if row == n {
                    break;
                }
                if e.id() != p.ents[row] {
                    continue;
                }
                for (i, c) in p.cols.iter().enumerate() {
                    if !c.writable || data[p.dirty_off[i] + row] == 0 {
                        continue;
                    }
                    let o = p.data_off[i] + row * c.size;
                    let src = &data[o..o + c.size];
                    match c.engine {
                        Some(en) => {
                            if !(en.unpack)(&mut e, c.id, src, &self.cfg) {
                                stats.rejected_writes += 1;
                            }
                        }
                        None => {
                            let m = e.get_mut_by_id(c.id).expect("query grants write access");
                            // SAFETY: script components are `size` plain bytes.
                            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), m.into_inner().as_ptr(), c.size) };
                        }
                    }
                }
                row += 1;
            }
        }

        stats.ns[3] += lap(&mut clk);
        // Commands and messages.
        if self.commands || !self.writers.is_empty() {
            let op = out.call(&mut *store, ())?;
            let data = memory.data(&*store);
            let r = range(data.len(), op, 8)?;
            let (ptr, len) = (rd_u32(data, r.start), rd_u32(data, r.start + 4) as usize);
            if len > self.cfg.max_cmd_bytes {
                stats.rejected_cmds += 1;
                return Ok(());
            }
            let bytes = &data[range(data.len(), ptr, len)?];
            self.queue_commands(bytes, commands, stats);
        }
        stats.ns[4] += lap(&mut clk);
        Ok(())
    }
}

impl SysCtx {
    /// One run on the D2 path: the builtin reads and writes Bevy's columns
    /// in place, so there is no staging. Before the call, one descriptor per
    /// (table, column) and the query directory; after it, change ticks and
    /// in-place repair for every row the guest wrote.
    #[allow(clippy::too_many_arguments)]
    fn direct_run_apply(
        &mut self,
        g: &mut direct::DirectInst,
        time: Option<&Time>,
        frame: u32,
        ticks: &SystemChangeTick,
        commands: &mut Commands,
        cells: UgcCells,
        stats: &mut RunStats,
    ) -> Result<(), Fail> {
        use ugc_builtin::direct::{Col as DCol, SLOTS};
        let RunFn::Direct(run) = &self.run else { unreachable!("direct instance with a staged run") };
        let this = ticks.this_run();
        let lap = |t: &mut std::time::Instant| {
            let n = t.elapsed().as_nanos() as u64;
            *t = std::time::Instant::now();
            n
        };
        let mut clk = std::time::Instant::now();
        // SAFETY: see `UgcCells`. Descriptors cover only columns this
        // system's queries declared (writable only for write terms), for the
        // tables those queries matched, and are cleared before returning.
        let tables = unsafe { &cells.0.storages().tables };
        let cap = self.cfg.max_rows_per_query;
        let mut ent_offs = [0u32; 16];
        ent_offs[1] = 4;
        {
            let h = &mut g.store.data_mut().h;
            let mut slot = 0usize;
            for p in self.queries.iter_mut() {
                p.runs.clear();
                let m = p.matcher.as_mut().expect("checked at load");
                m.update_archetypes_unsafe_world_cell(cells.0);
                let first = slot;
                let mut n = 0;
                for tid in m.matched_tables() {
                    let len = tables[tid].entity_count() as usize;
                    let take = len.min(cap - n);
                    stats.truncated_rows += (len - take) as u64;
                    if take == 0 {
                        continue;
                    }
                    if slot + 1 + p.cols.len() > SLOTS {
                        return Err(Fail::Abi("too many tables for the direct path"));
                    }
                    // `row` holds the table's first slot here.
                    p.runs.push(Run { table: tid, start: 0, len: take, row: slot });
                    slot += 1 + p.cols.len();
                    n += take;
                }
                p.n = n;
                h.info[2 * p.guest_id as usize] = first as u32;
                h.info[2 * p.guest_id as usize + 1] = p.runs.len() as u32;
                let nw = p.cols.iter().filter(|c| c.writable).count();
                p.dirty_scratch.clear();
                p.dirty_scratch.resize(n * nw, 0);
                let mut rest: &mut [u8] = &mut p.dirty_scratch;
                for run in &p.runs {
                    let t = &tables[run.table];
                    // SAFETY (both): the entity slice and columns hold `len`
                    // live rows; access is declared by this system's queries.
                    h.cols[run.row] = unsafe { DCol::set(t.entities().as_ptr().cast(), 8, run.len, false, false, ent_offs, None) };
                    for (i, c) in p.cols.iter().enumerate() {
                        let col = t.get_column(c.id).expect("table holds queried column");
                        let base = unsafe { col.get_data_unchecked(table_row(0)).as_ptr() };
                        let dirty = if c.writable {
                            let (d, r) = std::mem::take(&mut rest).split_at_mut(run.len);
                            rest = r;
                            Some(d)
                        } else {
                            None
                        };
                        h.cols[run.row + 1 + i] =
                            unsafe { DCol::set(base, c.size_bevy, run.len, c.writable, c.engine.is_some(), c.doffs, dirty) };
                    }
                }
            }
        }
        stats.ns[1] += lap(&mut clk);

        let (el, dt) = time.map_or((0.0, 0.0), |t| (t.elapsed_secs_f64(), t.delta_secs()));
        g.store.set_epoch_deadline(self.cfg.run_budget_ticks);
        let r = run.call(&mut g.store, (el, dt, frame));
        // No descriptor may outlive this call, trap or not.
        g.store.data_mut().h.clear();
        stats.ns[2] += lap(&mut clk);

        // Writes already landed, even if the guest trapped: stamp and repair
        // every dirty row either way.
        for p in &self.queries {
            let mut d0 = 0;
            for run in &p.runs {
                let t = &tables[run.table];
                for c in p.cols.iter().filter(|c| c.writable) {
                    let dirty = &p.dirty_scratch[d0..d0 + run.len];
                    d0 += run.len;
                    if !dirty.iter().any(|&d| d != 0) {
                        continue;
                    }
                    let col = t.get_column(c.id).expect("table holds queried column");
                    // SAFETY: write access held; no reference into the column is live.
                    let base = unsafe { col.get_data_unchecked(table_row(0)).as_ptr().cast_mut() };
                    let ticks = unsafe { col.get_changed_ticks_slice(t.entity_count() as usize) };
                    let ticks = &ticks[..run.len];
                    let written = match c.engine {
                        Some(en) => {
                            // SAFETY: rows 0..len are live engine Ts.
                            let (w, fixed) = unsafe { (en.fix_run)(base, ticks, dirty, this, &self.cfg) };
                            stats.rejected_writes += fixed;
                            w
                        }
                        None => {
                            let mut w = 0;
                            for (tk, _) in ticks.iter().zip(dirty).filter(|(_, d)| **d != 0) {
                                // SAFETY: write access held.
                                unsafe { *tk.get() = this };
                                w += 1;
                            }
                            w
                        }
                    };
                    if written > 0 {
                        bump_summary(col, this);
                    }
                }
            }
        }
        stats.ns[3] += lap(&mut clk);
        r?;

        if self.commands || !self.writers.is_empty() {
            let (bytes,) = g.out.call(&mut g.store, ())?;
            if bytes.len() > self.cfg.max_cmd_bytes {
                stats.rejected_cmds += 1;
            } else {
                self.queue_commands(&bytes, commands, stats);
            }
        }
        stats.ns[4] += lap(&mut clk);
        Ok(())
    }

    /// Parse a run's command stream and queue it for the next sync point.
    fn queue_commands(&self, bytes: &[u8], commands: &mut Commands, stats: &mut RunStats) {
        let (cmds, err) = cmds::parse(bytes, self.cfg.max_cmds_per_run);
        if let Some(e) = err {
            stats.rejected_cmds += 1;
            if matches!(e, cmds::CmdError::Malformed(_)) {
                // Don't apply half of a corrupt stream.
                return;
            }
        }
        if !cmds.is_empty() {
            let a = ApplyCtx {
                script: self.script,
                module: self.module.clone(),
                status: self.status.clone(),
                writers: self.writers.clone(),
                commands: self.commands,
                cfg: self.cfg.clone(),
            };
            commands.queue(move |world: &mut World| a.apply(world, cmds));
        }
    }
}

fn bump_summary(col: &bevy_ecs::storage::Column, this: Tick) {
    if let Some(s) = col.get_summary_tick() {
        s.set(this);
    }
}

/// The world cell, handed to script systems with **no access of its own**.
///
/// Safety argument: a script system only uses it to reach the table columns
/// of components its own `Query<FilteredEntityMut>` params declared (reads
/// for read terms, writes for write terms), at rows of entities those queries
/// just matched, and holds no query item while doing so. The scheduler
/// already guarantees no conflicting system runs at the same time, because
/// the queries declare that access.
#[derive(Clone, Copy)]
pub struct UgcCells<'w>(UnsafeWorldCell<'w>);

// SAFETY: declares no access and reads nothing itself; see the type docs for
// how the cell is used.
unsafe impl SystemParam for UgcCells<'_> {
    type State = ();
    type Item<'w, 's> = UgcCells<'w>;
    fn init_state(_: &mut World) {}
    fn init_access(_: &(), _: &mut BevySystemMeta, _: &mut SystemAccess, _: &mut World) {}
    unsafe fn get_param<'w, 's>(
        _: &'s mut (),
        _: &BevySystemMeta,
        world: UnsafeWorldCell<'w>,
        _: Tick,
    ) -> Result<UgcCells<'w>, SystemParamValidationError> {
        Ok(UgcCells(world))
    }
}

#[derive(Default)]
struct RunStats {
    rejected_writes: u64,
    rejected_cmds: u64,
    truncated_rows: u64,
    ns: [u64; 5],
}

struct ApplyCtx {
    script: ScriptId,
    module: Arc<str>,
    status: Arc<Mutex<ScriptStatus>>,
    writers: Arc<HashMap<String, usize>>,
    commands: bool,
    cfg: UgcConfig,
}

enum Resolved {
    Engine(EngineEntry),
    Script(ScriptComp),
}

impl ApplyCtx {
    fn resolve(&self, world: &mut World, kind: Kind, name: &str, size: Option<usize>) -> Option<Resolved> {
        match kind {
            Kind::Engine => {
                let e = *world.resource::<UgcRegistry>().engine.get(name)?;
                (size.is_none_or(|s| s == e.size)).then_some(Resolved::Engine(e))
            }
            Kind::Script => {
                let key = script_key(&self.module, name);
                let existing = world.resource::<UgcRegistry>().script.get(&key).copied();
                let c = match (existing, size) {
                    (Some(c), _) => c,
                    // First sighting via a command: the layout is the byte length, align 1..8.
                    (None, Some(s)) => script_component(world, &self.module, name, s, align_for(s)).ok()?,
                    (None, None) => return None,
                };
                (size.is_none_or(|s| s == c.size)).then_some(Resolved::Script(c))
            }
        }
    }

    fn owned(&self, world: &World, e: Entity) -> bool {
        world.get::<ScriptOwned>(e) == Some(&ScriptOwned(self.script))
    }

    fn apply(self, world: &mut World, cmds: Vec<Cmd>) {
        let mut rejected = 0u64;
        let mut dropped_msgs = 0u64;
        let mut alive_delta: isize = 0;
        let alive0 = self.status.lock().unwrap().spawned_alive;
        for c in cmds {
            let ok = match c {
                Cmd::Message(name, bytes) => {
                    let ok = self.writers.get(&name) == Some(&bytes.len());
                    if ok {
                        let mut bus = world.resource_mut::<UgcMessages>();
                        let ch = bus.chans.get_mut(&format!("{}:{name}", self.module)).expect("declared at load");
                        if ch.cur.len() / ch.size < self.cfg.max_msgs_per_channel_frame {
                            ch.cur.extend_from_slice(&bytes);
                        } else {
                            dropped_msgs += 1;
                        }
                    }
                    ok
                }
                _ if !self.commands => false,
                Cmd::Spawn(vals) => {
                    if (alive0 as isize + alive_delta) as usize >= self.cfg.max_spawned_per_script {
                        false
                    } else {
                        let res: Option<Vec<_>> = vals
                            .iter()
                            .map(|v| Some((self.resolve(world, v.kind, &v.name, Some(v.bytes.len()))?, &v.bytes)))
                            .collect();
                        match res {
                            Some(res) => {
                                let mut ew = world.spawn(ScriptOwned(self.script));
                                let mut all = true;
                                for (r, b) in res {
                                    all &= insert_value(&mut ew, r, b, &self.cfg);
                                }
                                alive_delta += 1;
                                all
                            }
                            None => false,
                        }
                    }
                }
                Cmd::Despawn(bits) => match Entity::try_from_bits(bits) {
                    Some(e) if world.get_entity(e).is_ok() && self.owned(world, e) => {
                        world.despawn(e);
                        alive_delta -= 1;
                        true
                    }
                    _ => false,
                },
                Cmd::Insert(bits, v) => match Entity::try_from_bits(bits) {
                    Some(e) if world.get_entity(e).is_ok() => {
                        match self.resolve(world, v.kind, &v.name, Some(v.bytes.len())) {
                            Some(r @ Resolved::Script(_)) => insert_value(&mut world.entity_mut(e), r, &v.bytes, &self.cfg),
                            Some(r @ Resolved::Engine(_)) if self.owned(world, e) => {
                                insert_value(&mut world.entity_mut(e), r, &v.bytes, &self.cfg)
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                },
                Cmd::Remove(bits, kind, name) => match Entity::try_from_bits(bits) {
                    Some(e) if world.get_entity(e).is_ok() => match self.resolve(world, kind, &name, None) {
                        Some(Resolved::Script(c)) => {
                            world.entity_mut(e).remove_by_id(c.id);
                            true
                        }
                        Some(Resolved::Engine(en)) if self.owned(world, e) => {
                            (en.remove)(&mut world.entity_mut(e));
                            true
                        }
                        _ => false,
                    },
                    _ => false,
                },
            };
            rejected += (!ok) as u64;
        }
        let mut s = self.status.lock().unwrap();
        s.rejected_cmds += rejected;
        s.dropped_msgs += dropped_msgs;
        s.spawned_alive = (alive0 as isize + alive_delta).max(0) as usize;
    }
}

fn align_for(size: usize) -> usize {
    [8, 4, 2, 1].into_iter().find(|a| size % a == 0).unwrap_or(1)
}

fn insert_value(ew: &mut EntityWorldMut, r: Resolved, bytes: &[u8], cfg: &UgcConfig) -> bool {
    match r {
        Resolved::Engine(e) => (e.insert)(ew, bytes, cfg),
        Resolved::Script(c) => {
            if bytes.len() != c.size {
                return false;
            }
            // 8-aligned scratch so the pointer satisfies any script layout.
            let mut buf = vec![0u64; c.size.div_ceil(8).max(1)];
            // SAFETY: buf has room for `size` bytes.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.as_mut_ptr().cast::<u8>(), c.size) };
            // SAFETY: the component is `size` plain bytes with no drop; Bevy
            // copies them out of `buf`, which we then free as u64s.
            unsafe { ew.insert_by_id(c.id, OwningPtr::new(NonNull::new_unchecked(buf.as_mut_ptr().cast()))) };
            true
        }
    }
}

/// The Bevy component id behind a script component, if it exists yet.
pub fn script_component_id(world: &World, module: &str, name: &str) -> Option<ComponentId> {
    world.resource::<UgcRegistry>().script.get(&script_key(module, name)).map(|c| c.id)
}

/// Read a script component's bytes from the host (for engine code, tools
/// and tests). `T` must be the plain-data mirror of the script's type.
pub fn get_script_component<T: Copy>(world: &World, e: Entity, module: &str, name: &str) -> Option<T> {
    let c = *world.resource::<UgcRegistry>().script.get(&script_key(module, name))?;
    assert_eq!(c.size, std::mem::size_of::<T>(), "size mismatch for {name}");
    let p = world.get_by_id(e, c.id)?;
    // SAFETY: sizes match and T is plain data (caller contract); unaligned
    // read so T's alignment needn't match the registered one.
    Some(unsafe { p.as_ptr().cast::<T>().read_unaligned() })
}

/// Attach a script component from the host (e.g. level data seeding a
/// script's state). Registers it if the script hasn't been loaded yet.
pub fn insert_script_component<T: Copy>(world: &mut World, e: Entity, module: &str, name: &str, v: T) -> anyhow::Result<()> {
    let (size, align) = (std::mem::size_of::<T>(), std::mem::align_of::<T>());
    let c = script_component(world, module, name, size, align)?;
    // SAFETY: T is Copy plain data of exactly `size` bytes.
    let bytes = unsafe { std::slice::from_raw_parts((&v as *const T).cast::<u8>(), size) };
    let mut ew = world.get_entity_mut(e).map_err(|e| anyhow!("{e}"))?;
    insert_value(&mut ew, Resolved::Script(c), bytes, &UgcConfig::default());
    Ok(())
}

/// Convenience for `App`.
pub trait UgcAppExt {
    fn load_ugc_script(&mut self, module: &str, wasm: &[u8]) -> anyhow::Result<ScriptId>;
}

impl UgcAppExt for App {
    fn load_ugc_script(&mut self, module: &str, wasm: &[u8]) -> anyhow::Result<ScriptId> {
        load_script(self.world_mut(), module, wasm)
    }
}


#[cfg(test)]
mod layout_tests {
    use super::*;

    /// `ents_match`/`write_ents` reinterpret `Entity` slices as `to_bits`.
    #[test]
    fn entity_repr_is_bits() {
        assert_eq!(std::mem::size_of::<Entity>(), 8);
        assert_eq!(std::mem::align_of::<Entity>(), 8);
        let mut w = World::new();
        let es: Vec<Entity> = (0..4).map(|_| w.spawn_empty().id()).collect();
        let mut g = vec![0u8; 32];
        write_ents(&es, &mut g);
        for (e, b) in es.iter().zip(g.chunks_exact(8)) {
            assert_eq!(u64::from_le_bytes(b.try_into().unwrap()), e.to_bits());
        }
        assert!(ents_match(&es, &g));
        g[3] ^= 1;
        assert!(!ents_match(&es, &g));
    }

    #[test]
    fn changed_segments_strict_and_inclusive() {
        let t = |v: &[u32]| v.iter().map(|&x| UnsafeCell::new(Tick::new(x))).collect::<Vec<_>>();
        let ticks = t(&[5, 9, 10, 10, 3, 11, 11, 11, 7]);
        let segs = |inclusive| {
            let mut v = vec![];
            changed_segments(&ticks, 10, 12, inclusive, &mut |a, l| v.push((a, l)));
            v
        };
        assert_eq!(segs(false), vec![(5, 3)]);
        assert_eq!(segs(true), vec![(2, 2), (5, 3)]);
        // Wraparound: since near u32::MAX, this just past 0.
        let ticks = t(&[u32::MAX - 1, 1, u32::MAX]);
        let mut v = vec![];
        changed_segments(&ticks, u32::MAX - 1, 2, false, &mut |a, l| v.push((a, l)));
        assert_eq!(v, vec![(1, 2)]);
        // Long run crossing the chunk size.
        let ticks = t(&[20; 100]);
        let mut v = vec![];
        changed_segments(&ticks, 10, 30, false, &mut |a, l| v.push((a, l)));
        assert_eq!(v, vec![(0, 100)]);
    }
}

#[cfg(test)]
mod micro {
    use super::*;
    use std::time::Instant;

    fn t<R>(label: &str, mut f: impl FnMut() -> R) {
        for _ in 0..5 {
            std::hint::black_box(f());
        }
        let mut v: Vec<f64> = (0..51)
            .map(|_| {
                let s = Instant::now();
                std::hint::black_box(f());
                s.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        v.sort_by(f64::total_cmp);
        println!("{label}: {:.1} µs", v[25]);
    }

    #[test]
    #[ignore]
    fn host_pieces() {
        for n in [10_000, 100_000] {
            println!("-- N = {n}");
            pieces(n);
        }
    }
    #[allow(non_snake_case)]
    fn pieces(N: usize) {
        let ticks: Vec<UnsafeCell<Tick>> = (0..N).map(|_| UnsafeCell::new(Tick::new(5))).collect();
        t("changed_segments (none changed)", || {
            let mut c = 0;
            changed_segments(&ticks, 10, 12, false, &mut |_, l| c += l);
            c
        });
        let mut w = World::new();
        let es: Vec<Entity> = (0..N).map(|_| w.spawn_empty().id()).collect();
        let mut g = vec![0u8; N * 8];
        write_ents(&es, &mut g);
        t("ents_match", || ents_match(std::hint::black_box(&es), std::hint::black_box(&g)));
        let cfg = UgcConfig::default();
        let mut col: Vec<Transform> = (0..N).map(|i| Transform::from_xyz(i as f32, 1.0, 2.0)).collect();
        let mut src = vec![0u8; N * 40];
        t("pack_run_t<Transform>", || unsafe { pack_run_t::<Transform>(col.as_ptr().cast(), N, &mut src) });
        let dirty = vec![1u8; N];
        t("unpack_run_t<Transform> all dirty", || unsafe {
            unpack_run_t::<Transform>(col.as_mut_ptr().cast(), &ticks, &dirty, &mut src, Tick::new(12), &cfg)
        });
        t("Transform::read only", || {
            src.chunks_exact(40).map(|b| Transform::read(b, &cfg).is_some() as u32).sum::<u32>()
        });
        t("memcpy 4.8 MB", || {
            let d: &mut [u8] = unsafe { std::slice::from_raw_parts_mut(col.as_mut_ptr().cast(), N * 40) };
            d.copy_from_slice(&src);
        });
    }
}
