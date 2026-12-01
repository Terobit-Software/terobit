//! Links `mirror_register` (see `terobit_v1_abi::crosspoints::mirror`) and
//! runs mirror syncs and writebacks against a real guest: before and after
//! each stage, after `main`, and around each flush.

use std::mem;

use bevy::ecs::world::World;
use terobit_v1_abi::{
    crosspoints::HOST_MODULE,
    ecs::direct::{DIRECT_UNAVAILABLE, DIRECT_UNKNOWN_QUERY},
    endpoints,
};
use wasmtime::{AsContextMut, Caller, Linker, Memory, Result, TypedFunc, bail};

use crate::{
    HostState,
    mirror::{
        MirrorGuest, MirrorRegistry, ModuleView, ReserveError, ReserveTrapped, sync_mirror,
        sync_mirrors, writeback_mirrors,
    },
};

type Reserve = TypedFunc<(i32, i32), i32>;

pub fn link(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap(HOST_MODULE, "mirror_register", mirror_register)?;
    Ok(())
}

/// A guest reached through a store or a caller.
pub struct WasmGuest<C> {
    ctx: C,
    memory: Memory,
    reserve: Option<Reserve>,
}

impl<C: AsContextMut<Data = HostState>> MirrorGuest for WasmGuest<C> {
    fn memory(&mut self) -> &mut [u8] {
        self.memory.data_mut(&mut self.ctx)
    }

    fn reserve(&mut self, query: u32, rows: u32) -> Result<i32, ReserveError> {
        let Some(reserve) = self.reserve.clone() else {
            return Err(ReserveError::Missing);
        };
        // the guest runs, but must not reach the world or re-enter mirrors
        let world = {
            let mut ctx = self.ctx.as_context_mut();
            let state = ctx.data_mut();
            state.in_reserve = true;
            state.world.take()
        };
        let result = reserve.call(&mut self.ctx, (query.cast_signed(), rows.cast_signed()));
        {
            let mut ctx = self.ctx.as_context_mut();
            let state = ctx.data_mut();
            state.world = world;
            state.in_reserve = false;
        }
        result.map_err(ReserveError::Trapped)
    }
}

/// Runs `f` with the module's mirrors, handle table and queries taken out of
/// its state, so the guest can be called in the middle.
fn with_mirrors<C: AsContextMut<Data = HostState>, R>(
    mut ctx: C,
    memory: Memory,
    reserve: Option<Reserve>,
    f: impl FnOnce(&ModuleView, &mut MirrorRegistry, &mut WasmGuest<C>) -> R,
) -> R {
    let (module, table, queries, mut mirrors) = {
        let mut ctx = ctx.as_context_mut();
        let state = ctx.data_mut();
        (
            state.id,
            mem::take(&mut state.handles),
            mem::take(&mut state.queries),
            mem::take(&mut state.mirrors),
        )
    };

    let view = ModuleView {
        module,
        table: &table,
        queries: &queries,
    };
    let mut guest = WasmGuest {
        ctx,
        memory,
        reserve,
    };
    let result = f(&view, &mut mirrors, &mut guest);

    let mut ctx = guest.ctx.as_context_mut();
    let state = ctx.data_mut();
    state.handles = table;
    state.queries = queries;
    state.mirrors = mirrors;
    result
}

/// Syncs every mirror of the module behind `store`. A trap in the reserve
/// export comes back as an error, so the caller can poison the module.
pub fn sync_instance(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) -> Result<(), ReserveTrapped> {
    if store.data().mirrors.is_empty() {
        // nothing will read the journal
        if let Some(mut log) =
            world.get_resource_mut::<crate::mirror::journal::ModuleStructureLog>()
        {
            log.take(store.data().id);
        }
        return Ok(());
    }
    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return Ok(());
    };
    let reserve = instance
        .get_typed_func::<(i32, i32), i32>(&mut *store, endpoints::MIRROR_RESERVE_ENDPOINT)
        .ok();
    with_mirrors(&mut *store, memory, reserve, |view, mirrors, guest| {
        sync_mirrors(world, view, mirrors, guest, false)
    })
}

/// Writes back every mirror of the module behind `store`.
pub fn writeback_instance(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) {
    if store.data().mirrors.is_empty() {
        return;
    }
    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return;
    };
    let (data, state) = memory.data_and_store_mut(&mut *store);
    writeback(world, data, state, false);
}

/// Writes back `state`'s mirrors from `data`.
pub fn writeback(world: &mut World, data: &mut [u8], state: &mut HostState, flush: bool) {
    let view = ModuleView {
        module: state.id,
        table: &state.handles,
        queries: &state.queries,
    };
    writeback_mirrors(world, &view, &mut state.mirrors, data, flush);
}

fn reserve_of(caller: &mut Caller<'_, HostState>) -> Option<Reserve> {
    caller
        .get_export(endpoints::MIRROR_RESERVE_ENDPOINT)
        .and_then(wasmtime::Extern::into_func)
        .and_then(|f| f.typed::<(i32, i32), i32>(&*caller).ok())
}

/// Syncs every mirror from inside a host call (after a flush's commands).
pub fn sync_caller(
    caller: &mut Caller<'_, HostState>,
    memory: Memory,
    world: &mut World,
) -> Result<(), ReserveTrapped> {
    if caller.data().mirrors.is_empty() {
        return Ok(());
    }
    let reserve = reserve_of(caller);
    with_mirrors(&mut *caller, memory, reserve, |view, mirrors, guest| {
        sync_mirrors(world, view, mirrors, guest, true)
    })
}

fn mirror_register(mut caller: Caller<'_, HostState>, query: i32, header_ptr: i32) -> Result<i32> {
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        bail!("guest has no exported `memory`");
    };
    let state = caller.data();
    if state.in_reserve {
        return Ok(DIRECT_UNAVAILABLE);
    }
    let Some(mut world) = state.world else {
        return Ok(DIRECT_UNAVAILABLE);
    };
    let Some(query) = u32::try_from(query)
        .ok()
        .filter(|q| state.queries.terms(*q).is_some())
    else {
        return Ok(DIRECT_UNKNOWN_QUERY);
    };
    caller
        .data_mut()
        .mirrors
        .register(query, header_ptr.cast_unsigned());

    // SAFETY: set by `with_world` for the length of this guest call; the
    // reserve export can't reach it, `WasmGuest::reserve` hides it
    let world = unsafe { world.as_mut() };
    let reserve = reserve_of(&mut caller);
    let result = with_mirrors(&mut caller, memory, reserve, |view, mirrors, guest| {
        sync_mirror(world, view, mirrors, query, guest)
    });
    match result {
        Ok(Ok(())) => Ok(0),
        Ok(Err(code)) => Ok(code),
        Err(e) => Err(wasmtime::Error::msg(
            snafu::Report::from_error(&e).to_string(),
        )),
    }
}
