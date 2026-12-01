//! Each opcode on its own, applied through the same path as a flush or the end
//! of a stage.

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use terobit_v1_abi::{
    commands::{CommandStatus, DESPAWN, INSERT, REMOVE, SPAWN},
    ecs::components::transform::TRANSFORM_COMPONENT_ID,
    handles::HANDLE_POOL_CAPACITY,
};

use super::*;
use crate::commands::parse_commands;

#[test]
fn spawn_binds_taken_handle_and_refills() {
    let mut h = Harness::new();
    let (_, entity) = h.spawn(&transform_component());

    assert_eq!(translation(&h.world, entity), Some([1.0, 2.0, 3.0]));
    assert_eq!(h.pool_count() as usize, HANDLE_POOL_CAPACITY);
    assert_no_reserved(&h, 1);
}

#[test]
fn spawned_entities_are_marked_with_their_owner() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);
    assert_eq!(
        h.world.get::<crate::owned::ModuleOwned>(entity),
        Some(&crate::owned::ModuleOwned {
            module: h.state.id(),
            handle,
        })
    );
}

#[test]
fn despawn_removes_entity_and_frees_slot() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);
    let live = h.table().live();

    assert_eq!(h.apply(&[despawn_record(handle)]), CommandStatus::OK);

    assert!(h.world.get_entity(entity).is_err());
    assert_eq!(h.table().state(handle), None);
    // the pool was already full, so the slot waits on the free list
    assert_eq!(h.table().live(), live - 1);
    assert_eq!(
        h.table().state(next_generation(handle)),
        Some(SlotState::Free)
    );
}

#[test]
fn stale_handle_is_rejected_after_despawn() {
    let mut h = Harness::new();
    let (handle, _) = h.spawn(&[]);
    assert_eq!(h.apply(&[despawn_record(handle)]), CommandStatus::OK);

    for record in [
        despawn_record(handle),
        insert_record(handle, &transform_component()),
        remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
    ] {
        let opcode = record.opcode;
        let status = h.apply(&[record]);
        assert_eq!(status.code, terobit_v1_abi::commands::STATUS_STALE_HANDLE);
        assert_eq!((status.record, status.opcode), (0, opcode));
    }
}

#[test]
fn double_despawn_in_one_buffer_rejects_both() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);

    let status = h.apply(&[despawn_record(handle), despawn_record(handle)]);

    assert_eq!(status.code, terobit_v1_abi::commands::STATUS_STALE_HANDLE);
    assert_eq!((status.record, status.opcode), (1, DESPAWN));
    // all or nothing: the first despawn didn't happen either
    assert!(h.world.get_entity(entity).is_ok());
    assert_eq!(h.table().state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn spawn_then_despawn_in_one_buffer() {
    let mut h = Harness::new();
    let baseline = h.entity_count();
    let handle = h.take();

    let status = h.apply(&[
        spawn_record(handle, &transform_component()),
        despawn_record(handle),
    ]);

    assert_eq!(status, CommandStatus::OK);
    assert_eq!(h.entity_count(), baseline);
    assert_eq!(h.table().state(handle), None);
    // the module's own despawn is never noticed
    assert_eq!(
        h.queued_notices(),
        [] as [terobit_v1_abi::handles::Handle; 0]
    );
    assert_no_reserved(&h, 0);
}

#[test]
fn insert_adds_and_replaces_components() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);
    assert_eq!(translation(&h.world, entity), None);

    assert_eq!(
        h.apply(&[insert_record(handle, &transform_component())]),
        CommandStatus::OK
    );
    assert_eq!(translation(&h.world, entity), Some([1.0, 2.0, 3.0]));

    assert_eq!(
        h.apply(&[insert_record(
            handle,
            &transform_component_at([4.0, 5.0, 6.0])
        )]),
        CommandStatus::OK
    );
    assert_eq!(translation(&h.world, entity), Some([4.0, 5.0, 6.0]));
    assert_eq!(h.table().state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn remove_drops_components_and_ignores_missing_ones() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&transform_component());

    let status = h.apply(&[
        remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
        // already gone, and an empty list: both fine
        remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
        remove_record(handle, &[]),
    ]);

    assert_eq!(status, CommandStatus::OK);
    assert_eq!(translation(&h.world, entity), None);
    assert!(h.world.get_entity(entity).is_ok());
}

#[test]
fn spawn_insert_remove_despawn_in_one_buffer() {
    let mut h = Harness::new();
    let first = h.take();
    let second = h.take();

    let status = h.apply(&[
        spawn_record(first, &[]),
        insert_record(first, &transform_component()),
        spawn_record(second, &transform_component()),
        remove_record(second, &[TRANSFORM_COMPONENT_ID]),
        insert_record(second, &transform_component_at([4.0, 5.0, 6.0])),
        despawn_record(second),
    ]);

    assert_eq!(status, CommandStatus::OK);
    let Some(entity) = h.table().resolve(first, &h.world) else {
        panic!("spawned handle {first:?} did not resolve");
    };
    assert_eq!(translation(&h.world, entity), Some([1.0, 2.0, 3.0]));
    assert_eq!(h.table().state(second), None);
}

#[test]
fn commands_after_a_despawn_in_the_same_buffer_see_a_stale_handle() {
    let mut h = Harness::new();
    let handle = h.take();
    let baseline = h.entity_count();

    let status = h.apply(&[
        spawn_record(handle, &[]),
        despawn_record(handle),
        insert_record(handle, &transform_component()),
    ]);

    assert_eq!(status.code, terobit_v1_abi::commands::STATUS_STALE_HANDLE);
    assert_eq!((status.record, status.opcode), (2, INSERT));
    assert_eq!(h.entity_count(), baseline);
}

#[test]
fn truncated_buffers_are_rejected() {
    let mut buffer = SPAWN.to_le_bytes().to_vec();
    buffer.extend_from_slice(&100u32.to_le_bytes());
    buffer.extend_from_slice(&[0; 10]);
    assert!(parse_commands(&buffer).is_err());
    assert!(parse_commands(&buffer[..5]).is_err());
}

#[test]
fn malformed_command_bytes_do_not_panic() {
    let mut seed: u32 = 0x1234_5678;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };

    let mut h = Harness::new();
    let mut known = vec![];
    for _ in 0..2_000 {
        let len = (next() % 64) as usize;
        let mut buffer: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // bias towards known opcodes with small lengths, sometimes naming a
        // real handle, so records reach the handle and component checks
        if buffer.len() >= 16 && next() % 2 == 0 {
            let opcode = [SPAWN, DESPAWN, INSERT, REMOVE][next() as usize % 4];
            buffer[0..4].copy_from_slice(&opcode.to_le_bytes());
            let payload = (len as u32 - 8).min(8 + next() % 24);
            buffer[4..8].copy_from_slice(&payload.to_le_bytes());
            if next() % 2 == 0 {
                let handle = if (opcode == SPAWN || known.is_empty()) && h.pool_count() > 0 {
                    h.take()
                } else if known.is_empty() {
                    continue;
                } else {
                    known[next() as usize % known.len()]
                };
                known.push(handle);
                buffer[8..16].copy_from_slice(&handle.to_le_bytes());
            }
        }
        let parsed = crate::commands::parse_prefix(&buffer);
        h.apply_parsed(&parsed);
        // the guest may scribble over its pool between calls, but it can't
        // take more than are there
        if h.pool_count() == 0 {
            h.state.handles.service_pool(&mut h.memory);
        }
        let at = 4 + (next() as usize) % (h.memory.len() - 4);
        h.memory[at] = next() as u8;
    }
}
