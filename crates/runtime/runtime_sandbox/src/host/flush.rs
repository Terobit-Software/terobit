use terobit_v1_abi::{crosspoints::HOST_MODULE, endpoints};
use wasmtime::{bail, Caller, Linker, Result};

use crate::{
    commands::{apply_buffer, parse_from_memory, write_status},
    host::mirror,
    HostState,
};

/// links `terobit_v1::flush_commands` (see
/// `terobit_v1_abi::crosspoints::commands`).
pub fn link(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap(HOST_MODULE, "flush_commands", flush_commands)?;
    Ok(())
}

/// Applies the buffer at `ptr..ptr + len` all or nothing, writes the command
/// status, and returns its code. A bad buffer is reported, never trapped on.
fn flush_commands(mut caller: Caller<'_, HostState>, ptr: i32, len: i32) -> Result<i32> {
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        bail!("guest has no exported `memory`");
    };
    let parsed = parse_from_memory(memory.data(&caller), ptr, len);

    let Some(mut world) = caller.data().world else {
        bail!("no world access");
    };
    let world = unsafe { world.as_mut() };

    let status = {
        let (data, state) = memory.data_and_store_mut(&mut caller);
        // mirror edits so far land first, as at the end of a stage
        mirror::writeback(world, data, state, true);
        apply_buffer(world, data, state, &parsed)
    };
    // then mirrors catch up with the commands
    if let Err(e) = mirror::sync_caller(&mut caller, memory, world) {
        bail!("{}", snafu::Report::from_error(&e));
    }

    // re-entrant call into the guest; it only returns a pointer
    let status_ptr = caller
        .get_export(endpoints::COMMAND_STATUS_PTR_ENDPOINT)
        .and_then(wasmtime::Extern::into_func);
    if let Some(func) = status_ptr {
        let ptr = func.typed::<(), i32>(&caller)?.call(&mut caller, ())?;
        if let Err(e) = write_status(memory.data_mut(&mut caller), ptr.cast_unsigned(), &status) {
            tracing::warn!(
                "Failed to write the guest's command status after a flush, it still gets the code: {}",
                snafu::Report::from_error(&e)
            );
        }
    } else {
        tracing::trace!(
            "guest has no `{}`, only returning the flush code",
            endpoints::COMMAND_STATUS_PTR_ENDPOINT
        );
    }

    Ok(status.code.cast_signed())
}
