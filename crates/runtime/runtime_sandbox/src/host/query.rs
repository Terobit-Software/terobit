//! Links the DIRECT query crosspoints (see
//! `terobit_v1_abi::crosspoints::query`). Each one only pulls guest memory,
//! the world and the module's state out of the caller and hands them to
//! [`crate::direct`], which checks every argument. Errors come back as
//! negative codes; the only trap is a guest without an exported `memory`.

use std::ptr::NonNull;

use bevy::ecs::world::World;
use terobit_v1_abi::crosspoints::HOST_MODULE;
use wasmtime::{bail, Caller, Linker, Memory, Result};

use crate::{
    direct::{self, DirectError},
    HostState,
};

pub fn link(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap(HOST_MODULE, "query_register", query_register)?;
    linker.func_wrap(HOST_MODULE, "view_bind", view_bind)?;
    linker.func_wrap(HOST_MODULE, "row_handle", row_handle)?;
    linker.func_wrap(HOST_MODULE, "get", get)?;
    linker.func_wrap(HOST_MODULE, "set", set)?;
    linker.func_wrap(HOST_MODULE, "get_range", get_range)?;
    linker.func_wrap(HOST_MODULE, "set_range", set_range)?;
    Ok(())
}

fn memory(caller: &mut Caller<'_, HostState>) -> Result<Memory> {
    match caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    {
        Some(memory) => Ok(memory),
        None => bail!("guest has no exported `memory`"),
    }
}

/// The world the current module call was given, if any.
fn world(caller: &Caller<'_, HostState>) -> Result<NonNull<World>, DirectError> {
    caller.data().world.ok_or(DirectError::Unavailable)
}

fn query_register(mut caller: Caller<'_, HostState>, ptr: i32, len: i32) -> Result<i32> {
    let memory = memory(&mut caller)?;
    // the registry is lent out while the mirror reserve export runs
    if caller.data().in_reserve {
        return Ok(DirectError::Unavailable.code());
    }
    let (data, state) = memory.data_and_store_mut(&mut caller);
    Ok(direct::code(
        "query_register",
        direct::register(&mut state.queries, data, ptr, len),
    ))
}

fn view_bind(mut caller: Caller<'_, HostState>, query: i32) -> i32 {
    let result = world(&caller).and_then(|mut world| {
        // SAFETY: set by `with_world` for the length of this guest call, and
        // nothing else touches the world while the guest runs
        let world = unsafe { world.as_mut() };
        let HostState {
            id,
            handles,
            queries,
            ..
        } = caller.data_mut();
        direct::bind(queries, world, *id, handles, query)
    });
    direct::code("view_bind", result)
}

fn row_handle(mut caller: Caller<'_, HostState>, view: i32, row: i32, out_ptr: i32) -> Result<i32> {
    let memory = memory(&mut caller)?;
    let (data, state) = memory.data_and_store_mut(&mut caller);
    Ok(direct::code(
        "row_handle",
        direct::row_handle(&state.queries, data, view, row, out_ptr),
    ))
}

fn get(
    caller: Caller<'_, HostState>,
    view: i32,
    row: i32,
    component: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32> {
    read_rows("get", caller, view, component, row, 1, out_ptr, out_len)
}

fn get_range(
    caller: Caller<'_, HostState>,
    view: i32,
    component: i32,
    first_row: i32,
    count: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32> {
    read_rows(
        "get_range",
        caller,
        view,
        component,
        first_row,
        count,
        out_ptr,
        out_len,
    )
}

fn set(
    caller: Caller<'_, HostState>,
    view: i32,
    row: i32,
    component: i32,
    in_ptr: i32,
    in_len: i32,
) -> Result<i32> {
    write_rows("set", caller, view, component, row, 1, in_ptr, in_len)
}

fn set_range(
    caller: Caller<'_, HostState>,
    view: i32,
    component: i32,
    first_row: i32,
    count: i32,
    in_ptr: i32,
    in_len: i32,
) -> Result<i32> {
    write_rows(
        "set_range",
        caller,
        view,
        component,
        first_row,
        count,
        in_ptr,
        in_len,
    )
}

#[allow(clippy::too_many_arguments)]
fn read_rows(
    call: &'static str,
    mut caller: Caller<'_, HostState>,
    view: i32,
    component: i32,
    first_row: i32,
    count: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32> {
    let memory = memory(&mut caller)?;
    let world = world(&caller);
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let result = world.and_then(|world| {
        // SAFETY: set by `with_world` for the length of this guest call, and
        // nothing else touches the world while the guest runs
        let world = unsafe { world.as_ref() };
        direct::get_range(
            &state.queries,
            world,
            &state.handles,
            data,
            view,
            component,
            first_row,
            count,
            out_ptr,
            out_len,
        )
    });
    Ok(direct::code(call, result))
}

#[allow(clippy::too_many_arguments)]
fn write_rows(
    call: &'static str,
    mut caller: Caller<'_, HostState>,
    view: i32,
    component: i32,
    first_row: i32,
    count: i32,
    in_ptr: i32,
    in_len: i32,
) -> Result<i32> {
    let memory = memory(&mut caller)?;
    let world = world(&caller);
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let result = world.and_then(|mut world| {
        // SAFETY: set by `with_world` for the length of this guest call, and
        // nothing else touches the world while the guest runs
        let world = unsafe { world.as_mut() };
        direct::set_range(
            &state.queries,
            world,
            &state.handles,
            data,
            view,
            component,
            first_row,
            count,
            in_ptr,
            in_len,
        )
    });
    Ok(direct::code(call, result))
}
