//! Engine configuration and guest loading for every design.

use ugc_builtin::{self, BuiltinOpts, Header};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use wasmtime::{
    CodeBuilder, Config, Engine, InstanceAllocationStrategy, Module, PoolingAllocationConfig, Store,
};

pub const GUEST_CALLS: &[u8] = include_bytes!("../guest_calls.wasm");
pub const GUEST_MEM: &[u8] = include_bytes!("../guest_mem.wasm");
pub const GUEST_MEM_SIMD: &[u8] = include_bytes!("../guest_mem_simd.wasm");
pub const WIT: &str = include_str!("../../wit/bench.wit");

/// Runtime knobs swept in Phase 3.
#[derive(Clone, Debug)]
pub struct Knobs {
    pub inlining: wasmtime::Inlining,
    pub interrupt: Interrupt,
    pub pooling: bool,
    pub pulley: bool,
    /// false = explicit bounds checks instead of guard pages + signals.
    pub signals: bool,
    pub cow: bool,
    /// Pack/unpack staging through contiguous table slices (vs a generic
    /// per-entity query).
    pub fastpack: bool,
    /// Bake the column layout into the builtin (designs C, C2, D, D2).
    pub fixed_layout: bool,
    /// Mem guests: use the typed-slice export for W2/W7 (`w2s`).
    pub typed: bool,
    /// Mem guests: use the build with Wasm SIMD enabled.
    pub simd: bool,
    /// Install the `ResourceLimiter` on every store.
    pub limiter: bool,
    /// Cap the Wasm stack at 64 KiB (`Config::max_wasm_stack`).
    pub small_stack: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    None,
    Epoch,
    Fuel,
}

impl Default for Knobs {
    fn default() -> Self {
        Self {
            inlining: wasmtime::Inlining::Yes,
            interrupt: Interrupt::Epoch,
            pooling: true,
            pulley: false,
            signals: true,
            cow: true,
            fastpack: true,
            fixed_layout: true,
            typed: false,
            simd: false,
            limiter: true,
            small_stack: false,
        }
    }
}

impl Knobs {
    pub fn label(&self) -> String {
        format!(
            "inl={:?} int={:?} pool={} pulley={} signals={} cow={} fastpack={} fixed_layout={} typed={} simd={} limiter={} small_stack={}",
            self.inlining, self.interrupt, self.pooling, self.pulley, self.signals, self.cow, self.fastpack, self.fixed_layout, self.typed, self.simd, self.limiter, self.small_stack
        )
    }

    pub fn engine(&self, max_instances: u32) -> Result<Engine> {
        let mut c = Config::new();
        c.compiler_inlining(self.inlining);
        match self.interrupt {
            Interrupt::None => {}
            Interrupt::Epoch => {
                c.epoch_interruption(true);
            }
            Interrupt::Fuel => {
                c.consume_fuel(true);
            }
        }
        if self.pulley {
            c.target("pulley64")?;
        }
        if !self.signals {
            // No guard pages / reservation tricks: every access is explicitly
            // bounds checked and nothing relies on signal handlers.
            c.signals_based_traps(false);
            c.memory_guard_size(0);
            if self.pooling {
                // Pooling needs a reservation >= the max memory size; with no
                // guard region and no signal handlers Wasmtime still emits an
                // explicit bounds check on every access.
                c.memory_reservation(64 << 20);
            } else {
                c.memory_reservation(0);
                c.memory_reservation_for_growth(1 << 20);
            }
        }
        c.memory_init_cow(self.cow);
        if self.small_stack {
            c.max_wasm_stack(64 << 10);
        }
        if self.pooling {
            let mut p = PoolingAllocationConfig::new();
            p.total_core_instances(max_instances.max(1) * 4 + 8);
            p.total_component_instances(max_instances.max(1) + 8);
            p.total_memories(max_instances.max(1) * 2 + 8);
            p.total_tables(max_instances.max(1) * 2 + 8);
            p.max_memory_size(64 << 20);
            if !self.signals {
                p.max_memory_size(64 << 20);
            }
            c.allocation_strategy(InstanceAllocationStrategy::Pooling(p));
        }
        Ok(Engine::new(&c)?)
    }
}

/// Arm the interruption mechanism for one call (a generous budget; Phase 5
/// tests the trap path).
pub fn arm<T>(store: &mut Store<T>, k: &Knobs) {
    match k.interrupt {
        Interrupt::None => {}
        Interrupt::Epoch => store.set_epoch_deadline(1 << 40),
        Interrupt::Fuel => {
            let _ = store.set_fuel(u64::MAX / 4);
        }
    }
}

/// Wrap the `calls` core module into a component that imports `ugc:ecs/data`.
pub fn calls_component_bytes() -> Result<Vec<u8>> {
    let mut resolve = wit_parser::Resolve::default();
    let pkg = resolve.push_str("bench.wit", WIT)?;
    let world = resolve.select_world(&[pkg], Some("bench"))?;
    let mut core = GUEST_CALLS.to_vec();
    wit_component::embed_component_metadata(
        &mut core,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
        false,
    )?;
    wit_component::ComponentEncoder::default()
        .module(&core)?
        .validate(true)
        .encode()
        .context("encode guest component")
}

/// Compile the guest component with the builtin linked in at compile time.
pub fn compile_builtin_component(
    engine: &Engine,
    opts: BuiltinOpts,
) -> Result<(wasmtime::component::Component, Duration, usize)> {
    let guest = calls_component_bytes()?;
    let wat = ugc_builtin::builtin_wat(opts);
    let mut b = CodeBuilder::new(engine);
    // SAFETY: the builtin is first-party trusted code (builtin.rs) and only
    // touches host memory through the bounds-checked intrinsics described by
    // `Header`, whose invariants `ColDesc::set` checks.
    unsafe {
        b.expose_unsafe_intrinsics("unsafe-intrinsics");
        b.compile_time_builtins_binary_or_text("ugc:ecs/data", wat.as_bytes(), None)?;
    }
    b.wasm_binary_or_text(&guest, None)?;
    let t = Instant::now();
    let c = b.compile_component()?;
    let dt = t.elapsed();
    let size = c.image_range().end as usize - c.image_range().start as usize;
    Ok((c, dt, size))
}

pub fn compile_core(engine: &Engine, bytes: &[u8]) -> Result<(Module, Duration, usize)> {
    let t = Instant::now();
    let m = Module::new(engine, bytes)?;
    let dt = t.elapsed();
    let size = m.image_range().end as usize - m.image_range().start as usize;
    Ok((m, dt, size))
}

/// Store data for the builtin designs. `Header` must be at offset 0: the
/// builtin reads it through `store-data-address`.
#[repr(C)]
pub struct BuiltinState {
    pub h: Header,
}
const _: () = assert!(std::mem::offset_of!(BuiltinState, h) == 0);
