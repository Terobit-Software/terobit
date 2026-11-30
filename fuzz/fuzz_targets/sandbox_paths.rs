//! Plays arbitrary modules through the DIRECT and MIRROR paths side by side
//! and checks they agree. See `runtime_sandbox::fuzz`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use runtime_sandbox::fuzz::{FuzzInput, run};

fuzz_target!(|input: FuzzInput| {
    run(&input);
});
