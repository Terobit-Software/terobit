//! Dump compiled machine code for inspection (objdump -d on the output).
#[path = "../builtin.rs"]
mod builtin;
#[path = "../wasm.rs"]
mod wasm;
fn main() -> anyhow::Result<()> {
    let k = wasm::Knobs::default();
    let e = k.engine(1)?;
    let l = builtin::Layout { stride: [48, 12, 4, 4], offs: [[0, 4, 8, 0], [0, 4, 8, 0], [0; 4], [0; 4]] };
    let (c, _, _) = wasm::compile_builtin_component(&e, builtin::BuiltinOpts { validate_and_dirty: false, fixed: Some(l) })?;
    std::fs::write("/tmp/claude-0/s/906023510368/scratchpad/builtin_d.cwasm", c.serialize()?)?;
    let (m, _, _) = wasm::compile_core(&e, wasm::GUEST_MEM)?;
    std::fs::write("/tmp/claude-0/s/906023510368/scratchpad/mem.cwasm", m.serialize()?)?;
    Ok(())
}
