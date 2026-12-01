//! Plays a random sequence of physics operations straight into
//! `runtime_physics`, no sandbox or wasm, and checks its invariants after
//! every tick. See `runtime_physics::fuzz`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use runtime_physics::fuzz::run;

fuzz_target!(|data: &[u8]| {
    run(data);
});
