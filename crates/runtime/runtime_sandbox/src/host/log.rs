use terobit_v1_abi::crosspoints::HOST_MODULE;
use wasmtime::{bail, Caller, Linker, Result};

use crate::HostState;

/// links `terobit_v1::log` (see `terobit_v1_abi::crosspoints::log`).
pub fn link(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap(HOST_MODULE, "log", log)?;
    tracing::info!("Linked {HOST_MODULE}::log");
    Ok(())
}

fn log(mut caller: Caller<'_, HostState>, ptr: i32, len: i32) -> Result<()> {
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        bail!("guest has no exported `memory`");
    };

    let start = ptr.cast_unsigned() as usize;
    let end = start + len.cast_unsigned() as usize;
    let Some(bytes) = memory.data(&caller).get(start..end) else {
        bail!("log message {start}..{end} is out of guest memory bounds");
    };

    tracing::info!(target: "wasm", "{}", String::from_utf8_lossy(bytes));
    Ok(())
}
