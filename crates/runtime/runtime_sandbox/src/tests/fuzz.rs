//! The differential fuzz harness (see `crate::fuzz`) on stable: random
//! inputs as a smoke test, and every crash the fuzzer found, kept as a
//! regression in `fuzz/regressions/sandbox_paths/`.

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use arbitrary::{Arbitrary, Unstructured};

use crate::fuzz::{FuzzInput, run, seed};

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

/// The fuzz target decodes its input with `arbitrary_take_rest`.
fn decode(bytes: &[u8]) -> Option<FuzzInput> {
    FuzzInput::arbitrary_take_rest(Unstructured::new(bytes)).ok()
}

#[test]
fn the_seed_scene_decodes_to_itself_and_runs() {
    let input = seed::physics_cubes1();
    let bytes = seed::encode(&input);
    let decoded = decode(&bytes).expect("the seed decodes");
    assert_eq!(format!("{decoded:?}"), format!("{input:?}"));
    run(&decoded);
}

/// Writes the seed corpus: `cargo nextest run -p runtime_sandbox --features
/// fuzzing --run-ignored only write_fuzz_seeds`.
#[test]
#[ignore = "writes fuzz/corpus/sandbox_paths"]
fn write_fuzz_seeds() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fuzz/corpus/sandbox_paths");
    std::fs::create_dir_all(&dir).unwrap();
    let bytes = seed::encode(&seed::physics_cubes1());
    std::fs::write(dir.join("physics_cubes1"), bytes).unwrap();
}
