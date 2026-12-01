//! values the format docs say never change once released are pinned here, so
//! a change shows up as a failing test instead of as packs that stop opening.
//! the limits are checked against each other

extern crate std;

use core::time::Duration;
use std::collections::HashSet;

use crate::integrity::{CERT, CHUNK, INDEX, KEY_ID, LICENSE, PACK, ROOT_PUBLIC_KEYS};
use crate::pack::*;
use crate::physics::*;
use crate::sandbox::*;
use crate::units::{KIB, MIB};

#[test]
fn hash_contexts_never_change() {
    // docs/formats/common/INTEGRITY.md#hashing
    assert_eq!(CHUNK, "terobit 2026-10-01 chunk");
    assert_eq!(INDEX, "terobit 2026-10-01 pack index");
    assert_eq!(KEY_ID, "terobit 2026-10-01 key id");
    assert_eq!(CERT, "terobit 2026-10-01 certificate");
    assert_eq!(PACK, "terobit 2026-10-01 pack signature");
    assert_eq!(LICENSE, "terobit 2026-10-01 license signature");
}

#[test]
fn hash_contexts_are_all_different() {
    let all = [CHUNK, INDEX, KEY_ID, CERT, PACK, LICENSE];
    let unique: HashSet<&str> = all.iter().copied().collect();
    assert_eq!(unique.len(), all.len());
}

#[test]
fn built_in_roots_are_distinct() {
    let unique: HashSet<&[u8; 32]> = ROOT_PUBLIC_KEYS.iter().collect();
    assert_eq!(unique.len(), ROOT_PUBLIC_KEYS.len());
}

#[test]
fn layout_constants_never_change() {
    assert_eq!(HEADER_LEN, 24);
    assert_eq!(TOC_LEN, 64);
    assert_eq!(KNOWN_HEADER_FLAGS, 0);
    // tbman v1 pins the zstd level: another one changes every chunk hash
    assert_eq!(ZSTD_LEVEL, 5);
}

#[test]
fn every_format_starts_at_version_1() {
    for version in [
        TBPK_CURRENT_VERSION,
        TBMAN_CURRENT_VERSION,
        TBSIG_CURRENT_VERSION,
        TBLIC_CURRENT_VERSION,
    ] {
        assert!(version >= 1);
    }
}

#[test]
fn chunk_sizes_are_ordered_powers_of_two() {
    for size in [MIN_CHUNK_SIZE, DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE] {
        assert!(size.is_power_of_two(), "{size}");
        assert!(is_valid_chunk_size(size), "{size}");
    }
    const { assert!(MIN_CHUNK_SIZE <= DEFAULT_CHUNK_SIZE && DEFAULT_CHUNK_SIZE <= MAX_CHUNK_SIZE) };
    // a large file is never smaller than a chunk can hold
    assert!(LARGE_FILE_THRESHOLD >= u64::from(MIN_CHUNK_SIZE));
    // the cache holds at least a few of the largest chunks
    assert!(CHUNK_CACHE_BYTES >= 2 * u64::from(MAX_CHUNK_SIZE));
}

#[test]
fn chunk_size_rule_checked_for_every_power_of_two_and_neighbours() {
    for shift in 0..32 {
        let size = 1u32 << shift;
        let in_range = (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&size);
        assert_eq!(is_valid_chunk_size(size), in_range, "{size}");
        for neighbour in [size.wrapping_sub(1), size.wrapping_add(1)] {
            if !neighbour.is_power_of_two() {
                assert!(!is_valid_chunk_size(neighbour), "{neighbour}");
            }
        }
    }
    for size in [
        0,
        u32::MAX,
        3 * MIN_CHUNK_SIZE,
        MIN_CHUNK_SIZE / 2,
        MAX_CHUNK_SIZE * 2,
    ] {
        assert!(!is_valid_chunk_size(size), "{size}");
    }
}

#[test]
fn section_limits_fit_their_contents() {
    // a signature section: header plus a certificate and signature, far under
    const { assert!(MAX_SIGNATURE_LEN >= 24 + 200) };
    const { assert!(MAX_SIGNATURE_LEN <= 64 * KIB) };
    const { assert!(MAX_MANIFEST_LEN <= 256 * MIB) };
    const { assert!(MIN_COMPRESSION_SAVINGS_PERCENT < 100) };
}

#[test]
fn path_limits_are_consistent() {
    const { assert!(MAX_SEGMENT_LEN <= MAX_PATH_LEN) };
    const { assert!(MAX_PATH_SEGMENTS >= 1) };
    // a path of all-maximum segments is longer than the path limit, so the
    // path limit is the one that bites
    const { assert!(MAX_PATH_SEGMENTS * (MAX_SEGMENT_LEN + 1) > MAX_PATH_LEN) };
    assert_eq!(MAX_PATH_LEN, 255);
}

#[test]
fn reserved_names_are_lowercase_unique_and_complete() {
    let unique: HashSet<&str> = RESERVED_NAMES.iter().copied().collect();
    assert_eq!(unique.len(), RESERVED_NAMES.len());
    for name in RESERVED_NAMES {
        assert!(
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
            "{name}"
        );
    }
    for name in ["con", "prn", "aux", "nul"] {
        assert!(unique.contains(name), "{name}");
    }
    for n in 0..=9 {
        assert!(unique.contains(std::format!("com{n}").as_str()));
        assert!(unique.contains(std::format!("lpt{n}").as_str()));
    }
}

#[test]
fn names_are_what_the_docs_say() {
    assert_eq!(SELF_NAMESPACE, "self");
    assert_eq!(DEV_MANIFEST_FILE, "manifest.toml");
    assert_eq!(MODULE_EXTENSION, ".wasm");
    assert_eq!(PACK_ASSET_SOURCE, "pack");
    assert_eq!(HOST_MODULES, ["terobit_v1"]);
}

#[test]
fn budget_ticks_round_up_and_never_reach_zero() {
    assert_eq!(budget_ticks(Duration::ZERO), 1);
    assert_eq!(budget_ticks(Duration::from_nanos(1)), 1);
    assert_eq!(budget_ticks(WASM_EPOCH_TICK), 1);
    assert_eq!(budget_ticks(WASM_EPOCH_TICK + Duration::from_nanos(1)), 2);
    assert_eq!(budget_ticks(Duration::from_secs(1)), 1000);
    assert_eq!(WASM_CYCLE_TICKS, 1250);
    assert_eq!(MAIN_WASM_TICKS, 5000);
    // absurd budgets saturate instead of wrapping (to 0, before this was fixed)
    assert_eq!(budget_ticks(Duration::MAX), u64::MAX);
    assert_eq!(
        budget_ticks(Duration::from_secs(u64::MAX / 1000)),
        u64::MAX / 1000 * 1000
    );
}

#[test]
fn sandbox_limits_fit_inside_each_other() {
    assert!(MAX_MODULE_MIRROR_BYTES < WASM_MEMORY_LIMIT as u64);
    assert_eq!(MAX_MIRROR_ROWS, MAX_MODULE_HANDLES);
    const { assert!(MAX_MIRROR_JOURNAL >= 1) };
    const { assert!(MAX_CACHED_MODULE_RENDER_ASSETS >= 1) };
    assert!(
        WASM_MEMORY_LIMIT.is_multiple_of(65_536),
        "the limit should be whole wasm pages"
    );
}

#[test]
fn units_are_binary() {
    assert_eq!(KIB, 1024);
    assert_eq!(MIB, 1024 * 1024);
}

#[test]
fn tick_rates_are_ordered_and_the_default_is_allowed() {
    const { assert!(MIN_TICK_RATE > 0) };
    const { assert!(MIN_TICK_RATE <= DEFAULT_TICK_RATE) };
    const { assert!(DEFAULT_TICK_RATE <= MAX_TICK_RATE) };
    assert_eq!(DEFAULT_TICK_RATE, 60);
}

#[test]
fn ticks_per_frame_is_bounded() {
    assert_eq!(MAX_PHYSICS_TICKS_PER_FRAME, 4);
    // a full frame's ticks at the fastest rate must still be a short span of
    // simulated time
    let worst = Duration::from_secs(1) / MAX_TICK_RATE * MAX_PHYSICS_TICKS_PER_FRAME;
    assert!(worst <= Duration::from_millis(20), "{worst:?}");
}

#[test]
fn default_gravity_is_earth_down_and_allowed() {
    assert_eq!(DEFAULT_GRAVITY, [0.0, -9.81, 0.0]);
    let magnitude = DEFAULT_GRAVITY.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!(magnitude <= MAX_GRAVITY);
    assert!(MAX_GRAVITY.is_finite() && MAX_GRAVITY > 0.0);
}

#[test]
fn shape_sizes_are_ordered_and_finite() {
    const { assert!(MIN_SHAPE_SIZE > 0.0) };
    const { assert!(MIN_SHAPE_SIZE < MAX_SHAPE_SIZE) };
    assert!(MAX_SHAPE_SIZE.is_finite());
    // a ray can always cross the largest shape
    const { assert!(MAX_RAY_LENGTH >= 2.0 * MAX_SHAPE_SIZE) };
    assert!(MAX_RAY_LENGTH.is_finite());
}

#[test]
fn physics_caps_fit_the_module_limits() {
    const { assert!(MAX_MODULE_BODIES > 0) };
    const { assert!(MAX_MODULE_BODIES <= MAX_MODULE_COLLIDERS) };
    const { assert!(MAX_MODULE_COLLIDERS <= MAX_MODULE_HANDLES) };
    const { assert!(MAX_QUERY_HITS > 0 && MAX_QUERY_HITS <= MAX_MODULE_COLLIDERS) };
    const { assert!(MAX_CONTACT_EVENTS_PER_TICK > 0) };
}

#[test]
fn body_and_collider_ranges_are_ordered_and_finite() {
    assert!(MAX_GRAVITY_SCALE.is_finite() && MAX_GRAVITY_SCALE >= 1.0);
    // the strongest a single body can be pulled stays finite in f32
    assert!((MAX_GRAVITY * MAX_GRAVITY_SCALE).is_finite());
    assert!(MAX_DAMPING.is_finite() && MAX_DAMPING > 0.0);
    assert!(MIN_DENSITY > 0.0 && MIN_DENSITY < MAX_DENSITY && MAX_DENSITY.is_finite());
    assert!((MIN_DENSITY..=MAX_DENSITY).contains(&DEFAULT_DENSITY));
    assert!(MAX_FRICTION.is_finite() && (0.0..=MAX_FRICTION).contains(&DEFAULT_FRICTION));
    assert_eq!(MAX_RESTITUTION, 1.0);
}

#[test]
fn extreme_shapes_keep_mass_finite_and_invertible() {
    // the heaviest body: the largest cuboid at the largest density, and its
    // inertia about its center (m * (2h)^2 / 6 for a cube)
    let side = 2.0 * MAX_SHAPE_SIZE;
    let mass = MAX_DENSITY * side * side * side;
    let inertia = mass * side * side / 6.0;
    assert!(mass.is_finite() && inertia.is_finite());
    // the lightest: a smallest sphere at the smallest density
    let r = MIN_SHAPE_SIZE;
    let mass = MIN_DENSITY * 4.0 / 3.0 * core::f32::consts::PI * r * r * r;
    let inertia = 0.4 * mass * r * r;
    assert!(mass > 0.0 && (1.0 / mass).is_finite());
    assert!(inertia > 0.0 && (1.0 / inertia).is_finite());
}
