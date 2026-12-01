//! the `physics_ops` fuzz harness (see `crate::fuzz`) on stable: the seed
//! scene, random inputs as a smoke test, and every crash the fuzzer found,
//! kept as a regression in `fuzz/regressions/physics_ops/`

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use crate::fuzz::{decode, encode, physics_cubes1, run, run_ops};

fn regressions() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fuzz/regressions/physics_ops")
}

#[test]
fn the_seed_scene_runs_and_round_trips() {
    let ops = physics_cubes1();
    assert_eq!(decode(&encode(&ops)), ops);
    run_ops(&ops);
}

#[test]
fn random_inputs_hold_every_invariant() {
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..200 {
        let len = (next() % 2048) as usize;
        let bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        run(&bytes);
    }
}

#[test]
fn fuzz_regressions_stay_fixed() {
    let Ok(entries) = std::fs::read_dir(regressions()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match std::fs::read(&path) {
            Ok(bytes) => run(&bytes),
            Err(e) => panic!("can't read regression {}: {e}", path.display()),
        }
    }
}

/// writes the seed corpus: `cargo nextest run -p runtime_physics
/// --run-ignored only write_fuzz_seeds`
#[test]
#[ignore = "writes fuzz/corpus/physics_ops"]
fn write_fuzz_seeds() {
    let dir = regressions().join("../../corpus/physics_ops");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("physics_cubes1"), encode(&physics_cubes1())).unwrap();
}
