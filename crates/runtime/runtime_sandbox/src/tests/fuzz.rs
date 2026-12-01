//! The differential fuzz harness (see `crate::fuzz`) on stable: random
//! inputs as a smoke test, and every crash the fuzzer found, kept as a
//! regression in `fuzz/regressions/sandbox_paths/`.

use arbitrary::{Arbitrary, Unstructured};

use crate::fuzz::{FuzzInput, run};

/// Runs the harness on `bytes` the way the fuzz target does.
fn run_bytes(bytes: &[u8]) {
    let mut u = Unstructured::new(bytes);
    if let Ok(input) = FuzzInput::arbitrary(&mut u) {
        run(&input);
    }
}

#[test]
fn random_inputs_agree_on_both_paths() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..300 {
        let len = (next() % 4096) as usize;
        let bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        run_bytes(&bytes);
    }
}

#[test]
fn fuzz_regressions_stay_fixed() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fuzz/regressions/sandbox_paths");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match std::fs::read(&path) {
            Ok(bytes) => run_bytes(&bytes),
            Err(e) => panic!("can't read regression {}: {e}", path.display()),
        }
    }
}
