//! the ABI is a contract with modules already compiled against it: every name,
//! opcode, status and error code here is pinned, and the helpers that size
//! guest buffers are checked at their edges. struct layouts are pinned by the
//! compile time asserts next to each struct

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

extern crate std;

use std::collections::HashSet;

use crate::commands::*;
use crate::ecs::components::{
    body, camera, collider, color, force, light, mesh, transform, velocity,
};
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
        (
            CONTACT_NOTICES_PTR_ENDPOINT,
            "_terobit_v1_contact_notices_ptr",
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
        STATUS_LIMIT_REACHED,
        STATUS_READ_ONLY_HANDLE,
    ];
    assert_eq!(statuses, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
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
    assert_eq!(body::RIGID_BODY_COMPONENT_ID, 6);
    assert_eq!(collider::COLLIDER_COMPONENT_ID, 7);
    assert_eq!(velocity::VELOCITY_COMPONENT_ID, 8);
    assert_eq!(force::EXTERNAL_FORCE_COMPONENT_ID, 9);
    assert_eq!(force::EXTERNAL_IMPULSE_COMPONENT_ID, 10);
    for id in 1..=10 {
        let size = component_size(id).unwrap();
        assert!(size > 0 && size.is_multiple_of(4), "{id}: {size}");
    }
    for id in [0, 11, 12, 100, u32::MAX / 2, u32::MAX] {
        assert_eq!(component_size(id), None, "{id}");
    }
}

#[test]
fn physics_component_layouts_never_change() {
    use core::mem::{align_of, offset_of, size_of};

    assert_eq!(component_size(6), Some(28));
    assert_eq!(component_size(7), Some(44));
    for id in 8..=10 {
        assert_eq!(component_size(id), Some(24), "{id}");
    }
    assert_eq!(size_of::<body::RigidBody>(), 28);
    assert_eq!(align_of::<body::RigidBody>(), 4);
    assert_eq!(offset_of!(body::RigidBody, kind), 0);
    assert_eq!(offset_of!(body::RigidBody, gravity_scale), 4);
    assert_eq!(offset_of!(body::RigidBody, linear_damping), 8);
    assert_eq!(offset_of!(body::RigidBody, angular_damping), 12);
    assert_eq!(offset_of!(body::RigidBody, locked_axes), 16);
    assert_eq!(offset_of!(body::RigidBody, ccd), 20);
    assert_eq!(offset_of!(body::RigidBody, can_sleep), 24);

    assert_eq!(size_of::<collider::Collider>(), 44);
    assert_eq!(align_of::<collider::Collider>(), 4);
    assert_eq!(offset_of!(collider::Collider, shape), 0);
    assert_eq!(offset_of!(collider::Collider, size), 4);
    assert_eq!(offset_of!(collider::Collider, density), 16);
    assert_eq!(offset_of!(collider::Collider, friction), 20);
    assert_eq!(offset_of!(collider::Collider, restitution), 24);
    assert_eq!(offset_of!(collider::Collider, sensor), 28);
    assert_eq!(offset_of!(collider::Collider, memberships), 32);
    assert_eq!(offset_of!(collider::Collider, filter), 36);
    assert_eq!(offset_of!(collider::Collider, report_events), 40);

    assert_eq!(offset_of!(velocity::Velocity, linear), 0);
    assert_eq!(offset_of!(velocity::Velocity, angular), 12);
    assert_eq!(offset_of!(force::ExternalForce, force), 0);
    assert_eq!(offset_of!(force::ExternalForce, torque), 12);
    assert_eq!(offset_of!(force::ExternalImpulse, linear), 0);
    assert_eq!(offset_of!(force::ExternalImpulse, angular), 12);
}

#[test]
fn query_layouts_flags_and_codes_never_change() {
    use crate::ecs::physics::*;
    use core::mem::offset_of;

    assert_eq!(QUERY_REQUEST_LEN, 80);
    assert_eq!(offset_of!(QueryRequest, position), 0);
    assert_eq!(offset_of!(QueryRequest, rotation), 12);
    assert_eq!(offset_of!(QueryRequest, direction), 28);
    assert_eq!(offset_of!(QueryRequest, max_distance), 40);
    assert_eq!(offset_of!(QueryRequest, shape), 44);
    assert_eq!(offset_of!(QueryRequest, size), 48);
    assert_eq!(offset_of!(QueryRequest, memberships), 60);
    assert_eq!(offset_of!(QueryRequest, filter), 64);
    assert_eq!(offset_of!(QueryRequest, flags), 68);
    assert_eq!(offset_of!(QueryRequest, exclude), 72);

    assert_eq!(QUERY_HIT_LEN, 40);
    assert_eq!(offset_of!(QueryHit, handle), 0);
    assert_eq!(offset_of!(QueryHit, flags), 8);
    assert_eq!(offset_of!(QueryHit, point), 12);
    assert_eq!(offset_of!(QueryHit, normal), 24);
    assert_eq!(offset_of!(QueryHit, distance), 36);

    assert_eq!(
        [QUERY_FLAG_SENSORS, QUERY_FLAG_HOLLOW, QUERY_FLAG_EXCLUDE],
        [1, 2, 4]
    );
    assert_eq!(QUERY_FLAG_ALL, 7);
    assert_eq!([HIT_FOREIGN, HIT_HANDLE_REFUSED], [1, 2]);
    assert_eq!(
        [
            QUERY_OUT_OF_BOUNDS,
            QUERY_BAD_REQUEST,
            QUERY_BUFFER_TOO_SMALL,
            QUERY_LIMIT_REACHED,
            QUERY_UNAVAILABLE
        ],
        [-1, -2, -3, -4, -5]
    );
    assert_eq!(
        [
            HANDLE_OUT_OF_BOUNDS,
            HANDLE_BAD_LENGTH,
            HANDLE_UNKNOWN_COMPONENT,
            HANDLE_STALE,
            HANDLE_NOT_FOREIGN,
            HANDLE_UNAVAILABLE
        ],
        [-1, -2, -3, -4, -5, -6]
    );
    assert!(NULL_HANDLE.is_null());
    assert!(!Handle::default().is_null());
    assert_eq!(NULL_HANDLE.to_le_bytes(), [0xff; 8]);
}

#[test]
fn physics_component_constants_never_change() {
    use body::*;
    use collider::*;

    assert_eq!(
        [
            BODY_KIND_DYNAMIC,
            BODY_KIND_FIXED,
            BODY_KIND_KINEMATIC_POSITION,
            BODY_KIND_KINEMATIC_VELOCITY
        ],
        [0, 1, 2, 3]
    );
    assert_eq!(
        [
            COLLIDER_SHAPE_CUBOID,
            COLLIDER_SHAPE_SPHERE,
            COLLIDER_SHAPE_CAPSULE,
            COLLIDER_SHAPE_CYLINDER
        ],
        [0, 1, 2, 3]
    );
    let locks = [
        LOCK_TRANSLATION_X,
        LOCK_TRANSLATION_Y,
        LOCK_TRANSLATION_Z,
        LOCK_ROTATION_X,
        LOCK_ROTATION_Y,
        LOCK_ROTATION_Z,
    ];
    assert_eq!(locks, [1, 2, 4, 8, 16, 32]);
    assert_eq!(locks.iter().fold(0, |all, bit| all | bit), LOCK_ALL);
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
    assert!(
        bytemuck::bytes_of(&ContactNotices::EMPTY)
            .iter()
            .all(|b| *b == 0)
    );
}

#[test]
fn contact_notice_layouts_kinds_and_flags_never_change() {
    use core::mem::offset_of;

    assert_eq!(CONTACT_NOTICE_CAPACITY, 128);
    assert_eq!(CONTACT_EVENT_LEN, 48);
    assert_eq!(align_of::<ContactEvent>(), 4);
    assert_eq!(offset_of!(ContactEvent, kind), 0);
    assert_eq!(offset_of!(ContactEvent, flags), 4);
    assert_eq!(offset_of!(ContactEvent, this), 8);
    assert_eq!(offset_of!(ContactEvent, other), 16);
    assert_eq!(offset_of!(ContactEvent, point), 24);
    assert_eq!(offset_of!(ContactEvent, normal), 36);

    assert_eq!(CONTACT_NOTICES_LEN, 6_156);
    assert_eq!(align_of::<ContactNotices>(), 4);
    assert_eq!(offset_of!(ContactNotices, count), 0);
    assert_eq!(offset_of!(ContactNotices, overflow), 4);
    assert_eq!(offset_of!(ContactNotices, dropped), 8);
    assert_eq!(offset_of!(ContactNotices, events), 12);

    assert_eq!((CONTACT_STARTED, CONTACT_STOPPED), (0, 1));
    assert_eq!(
        [
            CONTACT_SENSOR,
            CONTACT_REMOVED,
            CONTACT_OTHER_FOREIGN,
            CONTACT_OTHER_REFUSED,
            CONTACT_HAS_POINT
        ],
        [1, 2, 4, 8, 16]
    );
    assert_eq!(CONTACT_FLAG_ALL, 31);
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
