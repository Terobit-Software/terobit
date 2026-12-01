//! Despawn notices: entities removed by anything but the module's own
//! `DESPAWN`, and lazily cleaned up handles.

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use bevy::ecs::hierarchy::ChildOf;
use terobit_v1_abi::{
    commands::{CommandStatus, STATUS_ENTITY_GONE},
    notices::{DespawnNotices, DESPAWN_NOTICES_LEN, DESPAWN_NOTICE_CAPACITY},
};

use super::*;
use crate::{
    commands::write_status,
    owned::{drain_despawns, write_notices, ModuleDespawnLog, ModuleOwned, NoticeQueue},
};

/// Runs what happens before a stage: the log is drained into the table.
fn drain(h: &mut Harness) {
    let HostState {
        id,
        handles,
        notices,
        ..
    } = &mut h.state;
    drain_despawns(&mut h.world, *id, handles, notices);
}

#[test]
fn host_despawn_frees_the_slot_and_queues_a_notice() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);
    let (kept, _) = h.spawn(&[]);

    h.world.despawn(entity);
    drain(&mut h);

    assert_eq!(h.table().state(handle), None);
    assert_eq!(
        h.table().state(next_generation(handle)),
        Some(SlotState::Free)
    );
    assert_eq!(h.queued_notices(), vec![handle]);
    assert!(matches!(h.table().state(kept), Some(SlotState::Bound(_))));
}

#[test]
fn despawning_a_parent_notices_its_module_children() {
    let mut h = Harness::new();
    let (child, child_entity) = h.spawn(&[]);
    let (grandchild, grandchild_entity) = h.spawn(&[]);
    let parent = h.world.spawn_empty().id();
    h.world.entity_mut(child_entity).insert(ChildOf(parent));
    h.world
        .entity_mut(grandchild_entity)
        .insert(ChildOf(child_entity));

    h.world.despawn(parent);
    drain(&mut h);

    assert!(h.world.get_entity(child_entity).is_err());
    assert!(h.world.get_entity(grandchild_entity).is_err());
    let mut notices = h.queued_notices();
    notices.sort_by_key(|handle| handle.slot);
    let mut expected = vec![child, grandchild];
    expected.sort_by_key(|handle| handle.slot);
    assert_eq!(notices, expected);
    assert_eq!(h.table().state(child), None);
    assert_eq!(h.table().state(grandchild), None);
}

#[test]
fn the_modules_own_despawn_produces_no_notice() {
    let mut h = Harness::new();
    let (handle, _) = h.spawn(&[]);

    assert_eq!(h.apply(&[despawn_record(handle)]), CommandStatus::OK);
    drain(&mut h);

    assert_eq!(
        h.queued_notices(),
        [] as [terobit_v1_abi::handles::Handle; 0]
    );
}

#[test]
fn own_despawn_of_a_parent_notices_only_the_children() {
    let mut h = Harness::new();
    let (parent, parent_entity) = h.spawn(&[]);
    let (child, child_entity) = h.spawn(&[]);
    h.world
        .entity_mut(child_entity)
        .insert(ChildOf(parent_entity));

    assert_eq!(h.apply(&[despawn_record(parent)]), CommandStatus::OK);

    // the child went with it, which the module didn't ask for
    assert_eq!(h.queued_notices(), vec![child]);
    assert_eq!(h.table().state(parent), None);
    assert_eq!(h.table().state(child), None);
}

#[test]
fn removing_the_marker_without_despawning_also_notices() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);

    h.world.entity_mut(entity).remove::<ModuleOwned>();
    drain(&mut h);

    // the entity lives on, but it's no longer the module's
    assert!(h.world.get_entity(entity).is_ok());
    assert_eq!(h.table().state(handle), None);
    assert_eq!(h.queued_notices(), vec![handle]);
}

#[test]
fn notices_are_drained_before_commands_are_checked() {
    let mut h = Harness::new();
    let (handle, entity) = h.spawn(&[]);
    h.world.despawn(entity);

    // the slot is freed first, so the handle is simply stale
    let status = h.apply(&[insert_record(handle, &transform_component())]);
    assert_eq!(status.code, terobit_v1_abi::commands::STATUS_STALE_HANDLE);
    assert_eq!(h.queued_notices(), vec![handle]);
}

#[test]
fn a_gone_entity_the_observer_missed_is_cleaned_up_lazily() {
    let mut h = Harness::new();
    let (named, named_entity) = h.spawn(&[]);
    let (despawned, despawned_entity) = h.spawn(&[]);
    h.world.remove_resource::<ModuleDespawnLog>();
    h.world.despawn(named_entity);
    h.world.despawn(despawned_entity);
    h.world.init_resource::<ModuleDespawnLog>();

    let status = h.apply(&[insert_record(named, &transform_component())]);
    assert_eq!(status.code, STATUS_ENTITY_GONE);
    assert_eq!(h.table().state(named), None);
    assert_eq!(h.queued_notices(), vec![named]);

    // the module's own despawn of a gone entity frees it without a notice
    assert_eq!(h.apply(&[despawn_record(despawned)]), CommandStatus::OK);
    assert_eq!(h.table().state(despawned), None);
    assert_eq!(h.queued_notices(), vec![named]);
}

#[test]
fn log_entries_for_other_modules_are_left_alone() {
    let mut a = Harness::new();
    let mut b = Harness::new();
    let (handle, _) = b.spawn(&[]);
    // move b's entity into a's world, as if both modules shared it
    let entity = a.world.spawn(ModuleOwned {
        module: b.state.id(),
        handle,
    });
    let entity = entity.id();
    a.world.despawn(entity);

    drain(&mut a);
    assert_eq!(
        a.queued_notices(),
        [] as [terobit_v1_abi::handles::Handle; 0]
    );
    let left = a
        .world
        .resource_mut::<ModuleDespawnLog>()
        .take(b.state.id());
    assert_eq!(left, vec![(handle, entity)]);
}

#[test]
fn notice_overflow_keeps_the_rest_queued() {
    let mut queue = NoticeQueue::default();
    let total = DESPAWN_NOTICE_CAPACITY + 6;
    let handles: Vec<Handle> = (0..total as u32)
        .map(|slot| Handle {
            slot,
            generation: 1,
        })
        .collect();
    for handle in &handles {
        queue.push(*handle);
    }

    let first = queue.take_batch();
    assert_eq!(first.count as usize, DESPAWN_NOTICE_CAPACITY);
    assert_eq!(first.overflow, 1);
    assert_eq!(&first.handles[..], &handles[..DESPAWN_NOTICE_CAPACITY]);

    let second = queue.take_batch();
    assert_eq!(second.count, 6);
    assert_eq!(second.overflow, 0);
    assert_eq!(&second.handles[..6], &handles[DESPAWN_NOTICE_CAPACITY..]);

    let empty = queue.take_batch();
    assert_eq!(empty, DespawnNotices::EMPTY);
}

#[test]
fn a_batch_that_couldnt_be_written_goes_back_in_order() {
    let mut queue = NoticeQueue::default();
    for slot in 0..(DESPAWN_NOTICE_CAPACITY as u32 + 2) {
        queue.push(Handle {
            slot,
            generation: 0,
        });
    }
    let before: Vec<Handle> = queue.iter().copied().collect();

    let batch = queue.take_batch();
    let mut memory = vec![0u8; 16];
    assert!(write_notices(&mut memory, 0, &batch).is_err());
    queue.restore(&batch);

    assert_eq!(queue.iter().copied().collect::<Vec<_>>(), before);
    assert!(memory.iter().all(|b| *b == 0));
}

#[test]
fn out_of_bounds_status_and_notice_buffers_do_not_panic() {
    let len = DESPAWN_NOTICES_LEN + 16;
    let notices = DespawnNotices::EMPTY;
    for ptr in [
        u32::MAX,
        u32::MAX - 3,
        (len - DESPAWN_NOTICES_LEN + 1) as u32,
    ] {
        let mut memory = vec![0u8; len];
        assert!(write_notices(&mut memory, ptr, &notices).is_err());
        assert!(write_status(&mut memory, ptr.max(len as u32 - 11), &CommandStatus::OK).is_err());
        assert!(memory.iter().all(|b| *b == 0));
    }

    let mut memory = vec![0xaa; len];
    assert!(write_notices(&mut memory, 16, &notices).is_ok());
    assert_eq!(
        bytemuck::pod_read_unaligned::<DespawnNotices>(&memory[16..16 + DESPAWN_NOTICES_LEN]),
        notices
    );
}
