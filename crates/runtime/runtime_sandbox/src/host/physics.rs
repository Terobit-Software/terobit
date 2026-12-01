//! Links the physics query and handle crosspoints (see
//! `terobit_v1_abi::crosspoints::{physics, handles}`). Each one only pulls
//! guest memory, the world and the module's state out of the caller and
//! hands them to [`crate::physics_query`], which checks every argument.
//! Errors come back as negative codes; the only trap is a guest without an
//! exported `memory`.

use terobit_v1_abi::{crosspoints::HOST_MODULE, handles::Handle};
use wasmtime::{Caller, Linker, Memory, Result, bail};

use crate::{
    HostState,
    physics_query::{self, HandleCallError, QueryError, QueryKind, handle_code, query_code},
};

pub(crate) fn link(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap(HOST_MODULE, "raycast", raycast)?;
    linker.func_wrap(HOST_MODULE, "raycast_all", raycast_all)?;
    linker.func_wrap(HOST_MODULE, "shapecast", shapecast)?;
    linker.func_wrap(HOST_MODULE, "overlap", overlap)?;
    linker.func_wrap(HOST_MODULE, "handle_get", handle_get)?;
    linker.func_wrap(HOST_MODULE, "handle_release", handle_release)?;
    Ok(())
}

fn memory(caller: &mut Caller<'_, HostState>) -> Result<Memory> {
    match caller.get_export("memory").and_then(|e| e.into_memory()) {
        Some(memory) => Ok(memory),
        None => bail!("guest has no exported `memory`"),
    }
}

fn handle(slot: i32, generation: i32) -> Handle {
    Handle {
        slot: slot as u32,
        generation: generation as u32,
    }
}

fn query(
    kind: QueryKind,
    mut caller: Caller<'_, HostState>,
    request_ptr: i32,
    hits_ptr: i32,
    hits_len: i32,
) -> Result<i32> {
    let memory = memory(&mut caller)?;
    // the world is lent out while the mirror reserve export runs
    if caller.data().in_reserve {
        return Ok(query_code(kind, Err(QueryError::Unavailable)));
    }
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let result = match state.world {
        Some(mut world) => {
            // SAFETY: set by `with_world` for the length of this guest call,
            // and nothing else touches the world while the guest runs
            let world = unsafe { world.as_mut() };
            let HostState {
                id,
                handles,
                physics_queries,
                physics_query_budget,
                ..
            } = state;
            physics_query::run(
                kind,
                world,
                physics_query::Caller {
                    module: *id,
                    table: handles,
                    queries: physics_queries,
                    budget: physics_query_budget,
                },
                data,
                request_ptr,
                hits_ptr,
                hits_len,
            )
        }
        None => Err(QueryError::Unavailable),
    };
    Ok(query_code(kind, result))
}

fn raycast(caller: Caller<'_, HostState>, request: i32, hits: i32, len: i32) -> Result<i32> {
    query(QueryKind::Raycast, caller, request, hits, len)
}

fn raycast_all(caller: Caller<'_, HostState>, request: i32, hits: i32, len: i32) -> Result<i32> {
    query(QueryKind::RaycastAll, caller, request, hits, len)
}

fn shapecast(caller: Caller<'_, HostState>, request: i32, hits: i32, len: i32) -> Result<i32> {
    query(QueryKind::Shapecast, caller, request, hits, len)
}

fn overlap(caller: Caller<'_, HostState>, request: i32, hits: i32, len: i32) -> Result<i32> {
    query(QueryKind::Overlap, caller, request, hits, len)
}

fn handle_get(
    mut caller: Caller<'_, HostState>,
    slot: i32,
    generation: i32,
    component: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32> {
    let memory = memory(&mut caller)?;
    if caller.data().in_reserve {
        return Ok(handle_code(
            "handle_get",
            Err(HandleCallError::HandleUnavailable),
        ));
    }
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let result = match state.world {
        Some(world) => {
            // SAFETY: as in `query`
            let world = unsafe { world.as_ref() };
            physics_query::get(
                world,
                &state.handles,
                data,
                handle(slot, generation),
                component,
                out_ptr,
                out_len,
            )
        }
        None => Err(HandleCallError::HandleUnavailable),
    };
    Ok(handle_code("handle_get", result))
}

fn handle_release(mut caller: Caller<'_, HostState>, slot: i32, generation: i32) -> Result<i32> {
    if caller.data().in_reserve {
        return Ok(handle_code(
            "handle_release",
            Err(HandleCallError::HandleUnavailable),
        ));
    }
    let state = caller.data_mut();
    let result = match state.world {
        Some(mut world) => {
            // SAFETY: as in `query`
            let world = unsafe { world.as_mut() };
            let HostState { id, handles, .. } = state;
            physics_query::release(world, *id, handles, handle(slot, generation))
        }
        None => Err(HandleCallError::HandleUnavailable),
    };
    Ok(handle_code("handle_release", result))
}
