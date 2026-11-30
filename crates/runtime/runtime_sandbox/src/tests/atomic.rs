//! All or nothing buffers, the status they report, and no leaked handles.

use bevy::transform::components::Transform;
use terobit_v1_abi::{
    commands::{
        CommandStatus, DESPAWN, INSERT, NO_RECORD, REMOVE, SPAWN, STATUS_BAD_COMPONENT,
        STATUS_BAD_PAYLOAD, STATUS_ENTITY_GONE, STATUS_MALFORMED_BUFFER, STATUS_STALE_HANDLE,
        STATUS_UNKNOWN_COMPONENT, STATUS_UNKNOWN_HANDLE, STATUS_UNKNOWN_OPCODE,
        STATUS_WRONG_HANDLE_STATE,
    },
    ecs::components::transform::TRANSFORM_COMPONENT_ID,
};

use super::*;
use crate::{
    commands::{ParsedBuffer, parse_from_memory, parse_prefix},
    owned::ModuleDespawnLog,
};

/// Everything a rejected buffer must leave alone.
#[derive(Debug, PartialEq)]
struct Snapshot {
    entities: u32,
    live: u32,
    existing: Option<SlotState>,
    existing_transform: Option<Transform>,
}

fn snapshot(h: &Harness, existing: Handle, entity: Entity) -> Snapshot {
    Snapshot {
        entities: h.entity_count(),
        live: h.table().live(),
        existing: h.table().state(existing),
        existing_transform: h.world.get::<Transform>(entity).copied(),
    }
}

#[test]
fn one_bad_record_rejects_the_whole_buffer_and_the_world_is_unchanged() {
    let mut h = Harness::new();
    let (existing, entity) = h.spawn(&transform_component());
    let (doomed, doomed_entity) = h.spawn(&[]);
    let fresh = h.take();
    let torn = h.take();
    let before = snapshot(&h, existing, entity);

    let status = h.apply(&[
        spawn_record(fresh, &transform_component()),
        insert_record(existing, &transform_component_at([9.0, 9.0, 9.0])),
        remove_record(existing, &[TRANSFORM_COMPONENT_ID]),
        despawn_record(doomed),
        // torn component record
        spawn_record(torn, &[0xff; 5]),
    ]);

    assert_eq!(
        status,
        CommandStatus {
            code: STATUS_BAD_COMPONENT,
            record: 4,
            opcode: SPAWN,
        }
    );
    assert_eq!(
        snapshot(&h, existing, entity),
        Snapshot {
            // the rejected spawn's handle was freed, then the pool refilled
            live: before.live,
            ..before
        }
    );
    assert!(h.world.get_entity(doomed_entity).is_ok());
    assert_eq!(
        h.table().state(doomed),
        Some(SlotState::Bound(doomed_entity))
    );
    assert_eq!(h.table().state(fresh), None);
    assert_eq!(h.table().state(torn), None);
}

#[test]
fn every_rejection_reports_its_code_index_and_opcode() {
    let mut h = Harness::new();
    let (bound, _) = h.spawn(&[]);
    let (stale, _) = h.spawn(&[]);
    assert_eq!(h.apply(&[despawn_record(stale)]), CommandStatus::OK);
    let (gone, gone_entity) = h.spawn(&[]);
    // gone without the observer seeing it, so only the lazy path finds it
    h.world.remove_resource::<ModuleDespawnLog>();
    h.world.despawn(gone_entity);
    h.world.init_resource::<ModuleDespawnLog>();

    let mut too_short = bound.to_le_bytes().to_vec();
    too_short.pop();
    let mut torn_ids = bound.to_le_bytes().to_vec();
    torn_ids.extend_from_slice(&[1, 0, 0]);

    let cases = [
        (
            GuestCommand {
                opcode: 99,
                payload: vec![],
            },
            STATUS_UNKNOWN_OPCODE,
        ),
        (
            GuestCommand {
                opcode: DESPAWN,
                payload: too_short.clone(),
            },
            STATUS_BAD_PAYLOAD,
        ),
        (
            GuestCommand {
                opcode: INSERT,
                payload: too_short,
            },
            STATUS_BAD_PAYLOAD,
        ),
        (
            GuestCommand {
                opcode: REMOVE,
                payload: torn_ids,
            },
            STATUS_BAD_PAYLOAD,
        ),
        (
            despawn_record(Handle {
                slot: 40_000,
                generation: 0,
            }),
            STATUS_UNKNOWN_HANDLE,
        ),
        (despawn_record(stale), STATUS_STALE_HANDLE),
        // still in the pool, never taken
        (
            spawn_record(h.pool_entry(0), &[]),
            STATUS_WRONG_HANDLE_STATE,
        ),
        (spawn_record(bound, &[]), STATUS_WRONG_HANDLE_STATE),
        (
            insert_record(bound, &component(TRANSFORM_COMPONENT_ID, [0u8; 3])),
            STATUS_BAD_COMPONENT,
        ),
        (
            insert_record(bound, &component(0xbeef, 0u32)),
            STATUS_UNKNOWN_COMPONENT,
        ),
        (remove_record(bound, &[0xbeef]), STATUS_UNKNOWN_COMPONENT),
        (
            insert_record(gone, &transform_component()),
            STATUS_ENTITY_GONE,
        ),
    ];

    for (bad, code) in cases {
        let opcode = bad.opcode;
        // a good record first, so the index is 1
        let status = h.apply(&[insert_record(bound, &transform_component()), bad]);
        assert_eq!(
            status,
            CommandStatus {
                code,
                record: 1,
                opcode,
            },
            "opcode {opcode}"
        );
    }
}

#[test]
fn malformed_and_unreadable_buffers_are_reported() {
    let mut h = Harness::new();
    let (bound, _) = h.spawn(&[]);

    let mut buffer = Vec::new();
    for record in [
        insert_record(bound, &transform_component()),
        insert_record(bound, &transform_component()),
    ] {
        buffer.extend_from_slice(&record.opcode.to_le_bytes());
        buffer.extend_from_slice(&(record.payload.len() as u32).to_le_bytes());
        buffer.extend_from_slice(&record.payload);
    }
    // a third header that claims more than is there
    buffer.extend_from_slice(&SPAWN.to_le_bytes());
    buffer.extend_from_slice(&64u32.to_le_bytes());
    buffer.extend_from_slice(&[0; 4]);

    let status = h.apply_parsed(&parse_prefix(&buffer));
    assert_eq!(
        status,
        CommandStatus {
            code: STATUS_MALFORMED_BUFFER,
            record: 2,
            opcode: 0,
        }
    );

    let memory = vec![0u8; 64];
    for (ptr, len) in [(60, 8), (-1, 8), (0, -1), (i32::MAX, i32::MAX)] {
        let parsed = parse_from_memory(&memory, ptr, len);
        assert_eq!(parsed, ParsedBuffer::unreadable());
        let status = h.apply_parsed(&parsed);
        assert_eq!(
            status,
            CommandStatus {
                code: STATUS_MALFORMED_BUFFER,
                record: NO_RECORD,
                opcode: 0,
            }
        );
    }
}

#[test]
fn handles_from_rejected_spawns_do_not_leak() {
    let mut h = Harness::new();
    let taken = [h.take(), h.take(), h.take()];
    let baseline = h.entity_count();

    let status = h.apply(&[
        spawn_record(taken[0], &transform_component()),
        spawn_record(taken[1], &[]),
        GuestCommand {
            opcode: 99,
            payload: vec![],
        },
        // after the failing record, still freed
        spawn_record(taken[2], &[]),
    ]);

    assert_eq!(status.code, STATUS_UNKNOWN_OPCODE);
    assert_eq!(h.entity_count(), baseline);
    for handle in taken {
        // stale, never back in the pool on the same generation
        assert_eq!(h.table().state(handle), None);
        assert!(!h.table().pooled().contains(&handle));
    }
    assert_no_reserved(&h, 0);

    // the next spawn still works
    let (_, entity) = h.spawn(&[]);
    assert!(h.world.get_entity(entity).is_ok());
}

#[test]
fn handles_before_a_malformed_record_do_not_leak() {
    let mut h = Harness::new();
    let taken = h.take();
    let record = spawn_record(taken, &[]);
    let mut buffer = record.opcode.to_le_bytes().to_vec();
    buffer.extend_from_slice(&(record.payload.len() as u32).to_le_bytes());
    buffer.extend_from_slice(&record.payload);
    buffer.extend_from_slice(&[1, 2, 3]);

    let status = h.apply_parsed(&parse_prefix(&buffer));

    assert_eq!(status.code, STATUS_MALFORMED_BUFFER);
    assert_eq!(status.record, 1);
    assert_eq!(h.table().state(taken), None);
    assert_no_reserved(&h, 0);
}

#[test]
fn a_rejected_despawn_of_a_gone_entity_still_frees_the_slot() {
    let mut h = Harness::new();
    let (gone, entity) = h.spawn(&[]);
    h.world.remove_resource::<ModuleDespawnLog>();
    h.world.despawn(entity);
    h.world.init_resource::<ModuleDespawnLog>();

    let status = h.apply(&[
        despawn_record(gone),
        GuestCommand {
            opcode: 99,
            payload: vec![],
        },
    ]);

    assert_eq!(status.code, STATUS_UNKNOWN_OPCODE);
    // the module's despawn didn't apply, so it's told the entity is gone
    assert_eq!(h.table().state(gone), None);
    assert_eq!(h.queued_notices(), vec![gone]);
}
