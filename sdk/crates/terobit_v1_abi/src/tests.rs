//! the ABI is a contract with modules already compiled against it: every name,
//! opcode, status and error code here is pinned, and the helpers that size
//! guest buffers are checked at their edges. struct layouts are pinned by the
//! compile time asserts next to each struct

extern crate std;

use std::collections::HashSet;

use crate::commands::*;
use crate::ecs::components::{camera, color, light, mesh, transform};
use crate::ecs::direct::*;
use crate::ecs::mirror::*;
use crate::endpoints::*;
use crate::handles::*;
use crate::notices::*;

#[test]
fn entrypoint_names_never_change() {
    let names = [
        (MAIN_ENTRYPOINT, "_terobit_v1_main"),
        (PRE_RENDER_ENTRYPOINT, "_terobit_v1_pre_render_update"),
        (POST_RENDER_ENTRYPOINT, "_terobit_v1_post_render_update"),
        (PRE_PHYSICS_ENTRYPOINT, "_terobit_v1_pre_physics_update"),
        (POST_PHYSICS_ENTRYPOINT, "_terobit_v1_post_physics_update"),
        (COMMANDS_PTR_ENDPOINT, "_terobit_v1_commands_ptr"),
        (COMMANDS_LEN_ENDPOINT, "_terobit_v1_commands_len"),
        (COMMANDS_CLEAR_ENDPOINT, "_terobit_v1_commands_clear"),
        (FRAME_INFO_PTR_ENDPOINT, "_terobit_v1_frame_info_ptr"),
        (HANDLE_POOL_PTR_ENDPOINT, "_terobit_v1_handle_pool_ptr"),
        (
            COMMAND_STATUS_PTR_ENDPOINT,
            "_terobit_v1_command_status_ptr",
        ),
        (
            DESPAWN_NOTICES_PTR_ENDPOINT,
            "_terobit_v1_despawn_notices_ptr",
        ),
        (MIRROR_RESERVE_ENDPOINT, "_terobit_v1_mirror_reserve"),
    ];
    let mut seen = HashSet::new();
    for (actual, expected) in names {
        assert_eq!(actual, expected);
        assert!(seen.insert(actual), "{actual} is used twice");
        assert!(actual.starts_with("_terobit_v1_"));
    }
}

#[test]
fn opcodes_never_change() {
    assert_eq!([SPAWN, DESPAWN, INSERT, REMOVE], [0, 1, 2, 3]);
}

#[test]
fn command_statuses_never_change_and_zero_is_ok() {
    let statuses = [
        STATUS_OK,
        STATUS_MALFORMED_BUFFER,
        STATUS_UNKNOWN_OPCODE,
        STATUS_BAD_PAYLOAD,
        STATUS_UNKNOWN_HANDLE,
        STATUS_STALE_HANDLE,
        STATUS_WRONG_HANDLE_STATE,
        STATUS_ENTITY_GONE,
        STATUS_BAD_COMPONENT,
        STATUS_UNKNOWN_COMPONENT,
    ];
    assert_eq!(statuses, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(CommandStatus::OK.code, STATUS_OK);
    assert_eq!(NO_RECORD, u32::MAX);
}

#[test]
fn query_and_mirror_error_codes_are_distinct_negatives() {
    let codes = [
        DIRECT_OUT_OF_BOUNDS,
        DIRECT_BAD_LENGTH,
        DIRECT_BAD_TERM,
        DIRECT_UNKNOWN_COMPONENT,
        DIRECT_DUPLICATE_COMPONENT,
        DIRECT_CONFLICTING_ACCESS,
        DIRECT_TOO_MANY_QUERIES,
        DIRECT_UNKNOWN_QUERY,
        DIRECT_STALE_VIEW,
        DIRECT_ROW_OUT_OF_RANGE,
        DIRECT_NOT_IN_QUERY,
        DIRECT_NOT_WRITABLE,
        DIRECT_BAD_COMPONENT,
        DIRECT_ROW_GONE,
        DIRECT_RANGE_TOO_LARGE,
        DIRECT_UNAVAILABLE,
        MIRROR_BAD_HEADER,
        MIRROR_TOO_MANY_ROWS,
        MIRROR_TOO_MANY_BYTES,
        MIRROR_RESERVE_FAILED,
        MIRROR_BUSY,
        MIRROR_NOT_REGISTERED,
    ];
    // -1 to -22, in order, so a code a module saw always means the same thing
    for (i, code) in codes.iter().enumerate() {
        assert_eq!(*code, -(i as i32) - 1);
    }
}

#[test]
fn component_ids_never_change_and_unknown_ids_have_no_size() {
    assert_eq!(transform::TRANSFORM_COMPONENT_ID, 1);
    assert_eq!(mesh::MESH_COMPONENT_ID, 2);
    assert_eq!(color::COLOR_COMPONENT_ID, 3);
    assert_eq!(camera::CAMERA_COMPONENT_ID, 4);
    assert_eq!(light::DIRECTIONAL_LIGHT_COMPONENT_ID, 5);
    for id in 1..=5 {
        let size = component_size(id).unwrap();
        assert!(size > 0 && size % 4 == 0, "{id}: {size}");
    }
    for id in [0, 6, 7, 100, u32::MAX / 2, u32::MAX] {
        assert_eq!(component_size(id), None, "{id}");
    }
}

#[test]
fn handles_round_trip_through_bytes_at_every_edge() {
    for slot in [0, 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
        for generation in [0, 1, u32::MAX] {
            let handle = Handle { slot, generation };
            let bytes = handle.to_le_bytes();
            assert_eq!(Handle::from_le_bytes(bytes), handle);
            assert_eq!(
                bytes,
                bytemuck::bytes_of(&handle),
                "little endian, slot first"
            );
        }
    }
    assert_eq!(
        Handle {
            slot: 0x0403_0201,
            generation: 0x0807_0605
        }
        .to_le_bytes(),
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
}

#[test]
fn empty_pool_and_notices_are_all_zero() {
    assert!(
        bytemuck::bytes_of(&HandlePool::EMPTY)
            .iter()
            .all(|b| *b == 0)
    );
    assert!(
        bytemuck::bytes_of(&DespawnNotices::EMPTY)
            .iter()
            .all(|b| *b == 0)
    );
    assert_eq!(HANDLE_POOL_CAPACITY, 256);
    assert_eq!(DESPAWN_NOTICE_CAPACITY, 64);
}

#[test]
fn dirty_words_round_up_to_whole_words() {
    for (capacity, words) in [
        (0, 0),
        (1, 1),
        (63, 1),
        (64, 1),
        (65, 2),
        (128, 2),
        (129, 3),
    ] {
        assert_eq!(dirty_words(capacity), words, "{capacity}");
    }
    // the largest guest capacity can't overflow on a 64 bit host
    assert_eq!(
        dirty_words(u32::MAX as usize),
        (u32::MAX as usize).div_ceil(64)
    );
    assert_eq!(dirty_words(usize::MAX), usize::MAX / 64 + 1);
}

#[test]
fn mirror_header_len_grows_by_one_column_per_term() {
    assert_eq!(mirror_header_len(0), MIRROR_HEADER_LEN);
    assert_eq!(mirror_header_len(1), MIRROR_HEADER_LEN + MIRROR_COLUMN_LEN);
    for terms in [2usize, 8, 255] {
        assert_eq!(
            mirror_header_len(terms) - mirror_header_len(terms - 1),
            MIRROR_COLUMN_LEN
        );
    }
    // a guest's term count is at most a u32; on a 64 bit host that fits
    #[cfg(target_pointer_width = "64")]
    assert_eq!(
        mirror_header_len(u32::MAX as usize),
        MIRROR_HEADER_LEN + u32::MAX as usize * MIRROR_COLUMN_LEN
    );
}

#[test]
fn command_buffer_limits() {
    assert_eq!(crate::commands::HEADER_LEN, 8);
    assert_eq!(MAX_COMMAND_BUFFER_SIZE, 50_000_000);
    assert_eq!(COMMAND_STATUS_LEN, 12);
}
