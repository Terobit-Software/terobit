#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
use bevy::ecs::world::World;
use terobit_v1_abi::handles::{Handle, HANDLE_POOL_CAPACITY, HANDLE_POOL_LEN};

use super::*;

const POOL_PTR: u32 = 64;

fn memory() -> Vec<u8> {
    vec![0; POOL_PTR as usize + HANDLE_POOL_LEN + 64]
}

fn pooled_table(max_live: u32) -> (HandleTable, Vec<u8>) {
    let mut table = HandleTable::with_max_live(max_live);
    table.set_pool_ptr(Some(POOL_PTR));
    let mut memory = memory();
    table.service_pool(&mut memory);
    (table, memory)
}

fn guest_count(memory: &[u8]) -> u32 {
    let at = POOL_PTR as usize;
    u32::from_le_bytes([memory[at], memory[at + 1], memory[at + 2], memory[at + 3]])
}

fn guest_handle(memory: &[u8], index: usize) -> Handle {
    let at = POOL_PTR as usize + 4 + index * 8;
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&memory[at..at + 8]);
    Handle::from_le_bytes(bytes)
}

fn set_guest_count(memory: &mut [u8], count: u32) {
    let at = POOL_PTR as usize;
    memory[at..at + 4].copy_from_slice(&count.to_le_bytes());
}

// pops the top `n` handles the same way the SDK does
fn guest_take(memory: &mut [u8], n: u32) -> Vec<Handle> {
    let count = guest_count(memory);
    let taken = (count - n..count)
        .rev()
        .map(|i| guest_handle(memory, i as usize))
        .collect();
    set_guest_count(memory, count - n);
    taken
}

fn reserved(table: &mut HandleTable) -> Handle {
    let handle = match table.allocate() {
        Ok(h) => h,
        Err(e) => panic!("allocate failed: {e}"),
    };
    table
        .slot_mut(handle)
        .map(|s| s.state = SlotState::Reserved)
        .ok();
    handle
}

#[test]
fn allocate_free_reuses_slot_with_next_generation() {
    let mut table = HandleTable::default();
    let a = reserved(&mut table);
    let b = reserved(&mut table);
    assert_eq!(
        a,
        Handle {
            slot: 0,
            generation: 0
        }
    );
    assert_eq!(
        b,
        Handle {
            slot: 1,
            generation: 0
        }
    );
    assert_eq!(table.live(), 2);

    assert!(matches!(table.free(a), Ok(None)));
    assert_eq!(table.live(), 1);
    assert_eq!(table.state(a), None);

    let c = reserved(&mut table);
    assert_eq!(
        c,
        Handle {
            slot: 0,
            generation: 1
        }
    );
}

#[test]
fn generation_never_wraps_slot_is_retired() {
    let mut table = HandleTable::default();
    let a = reserved(&mut table);
    table.slots[0].generation = u32::MAX;
    let a = Handle {
        generation: u32::MAX,
        ..a
    };

    assert!(table.free(a).is_ok());
    assert_eq!(table.state(a), Some(SlotState::Retired));
    assert_eq!(table.live(), 0);

    let next = reserved(&mut table);
    assert_eq!(
        next,
        Handle {
            slot: 1,
            generation: 0
        }
    );
    assert!(matches!(
        table.bind_with(a, || panic!("bound a retired slot")),
        Err(HandleError::WrongState { .. })
    ));
    let wrapped = Handle {
        slot: 0,
        generation: 0,
    };
    assert!(matches!(
        table.bind_with(wrapped, || panic!("bound a wrapped generation")),
        Err(HandleError::StaleGeneration { .. })
    ));
}

#[test]
fn stale_handle_is_rejected_and_does_not_resolve() {
    let mut world = World::new();
    let mut table = HandleTable::default();

    let old = reserved(&mut table);
    let entity = match table.bind_with(old, || world.spawn_empty().id()) {
        Ok(e) => e,
        Err(e) => panic!("bind failed: {e}"),
    };
    assert_eq!(table.resolve(old, &world), Some(entity));

    assert!(matches!(table.free(old), Ok(Some(e)) if e == entity));
    let new = reserved(&mut table);
    assert_eq!(new.slot, old.slot);
    let newer = match table.bind_with(new, || world.spawn_empty().id()) {
        Ok(e) => e,
        Err(e) => panic!("bind failed: {e}"),
    };

    assert_eq!(table.resolve(old, &world), None);
    assert_eq!(table.resolve(new, &world), Some(newer));
    assert!(matches!(
        table.bind_with(old, || panic!("bound a stale handle")),
        Err(HandleError::StaleGeneration {
            got: 0,
            current: 1,
            ..
        })
    ));
    assert!(matches!(
        table.free(old),
        Err(HandleError::StaleGeneration { .. })
    ));
}

#[test]
fn resolve_fails_once_entity_is_gone() {
    let mut world = World::new();
    let mut table = HandleTable::default();
    let handle = reserved(&mut table);
    let entity = match table.bind_with(handle, || world.spawn_empty().id()) {
        Ok(e) => e,
        Err(e) => panic!("bind failed: {e}"),
    };
    world.despawn(entity);
    assert_eq!(table.resolve(handle, &world), None);
}

#[test]
fn forged_and_rebound_handles_are_rejected() {
    let (mut table, mut memory) = pooled_table(MAX_MODULE_HANDLES);

    let forged = Handle {
        slot: 9_999,
        generation: 0,
    };
    assert!(matches!(
        table.bind_with(forged, || panic!("bound a forged slot")),
        Err(HandleError::UnknownSlot { slot: 9_999, .. })
    ));

    // still sitting in the pool, never taken by the guest
    let pooled = guest_handle(&memory, 0);
    assert!(matches!(
        table.bind_with(pooled, || panic!("bound a pooled slot")),
        Err(HandleError::WrongState {
            state: "pooled",
            ..
        })
    ));

    let taken = guest_take(&mut memory, 1)[0];
    assert!(table.sync_pool(&memory).is_ok());
    let mut world = World::new();
    assert!(table.bind_with(taken, || world.spawn_empty().id()).is_ok());
    assert!(matches!(
        table.bind_with(taken, || panic!("bound twice")),
        Err(HandleError::WrongState { state: "bound", .. })
    ));

    let wrong_generation = Handle {
        generation: 7,
        ..taken
    };
    assert!(matches!(
        table.bind_with(wrong_generation, || panic!("bound wrong generation")),
        Err(HandleError::StaleGeneration { .. })
    ));
}

#[test]
fn cap_limits_live_slots() {
    let (mut table, mut memory) = pooled_table(3);
    assert_eq!(table.live(), 3);
    assert_eq!(guest_count(&memory), 3);
    assert!(matches!(
        table.allocate(),
        Err(HandleError::CapReached { max: 3 })
    ));

    let taken = guest_take(&mut memory, 3);
    table.service_pool(&mut memory);
    assert_eq!(guest_count(&memory), 0);

    // a slot past the cap was never handed out
    let past_cap = Handle {
        slot: 3,
        generation: 0,
    };
    assert!(matches!(
        table.bind_with(past_cap, || panic!("bound past the cap")),
        Err(HandleError::UnknownSlot { .. })
    ));

    assert!(table.free(taken[0]).is_ok());
    table.service_pool(&mut memory);
    assert_eq!(guest_count(&memory), 1);
    assert_eq!(table.live(), 3);
}

#[test]
fn default_cap_is_enforced() {
    let mut table = HandleTable::default();
    for _ in 0..MAX_MODULE_HANDLES {
        assert!(table.allocate().is_ok());
    }
    assert!(matches!(
        table.allocate(),
        Err(HandleError::CapReached { .. })
    ));
}

#[test]
fn refill_tops_up_only_to_capacity() {
    let (mut table, mut memory) = pooled_table(MAX_MODULE_HANDLES);
    assert_eq!(guest_count(&memory) as usize, HANDLE_POOL_CAPACITY);
    assert_eq!(table.live() as usize, HANDLE_POOL_CAPACITY);

    // nothing taken: a second refill adds nothing
    table.service_pool(&mut memory);
    assert_eq!(table.live() as usize, HANDLE_POOL_CAPACITY);

    let taken = guest_take(&mut memory, 10);
    table.service_pool(&mut memory);
    assert_eq!(guest_count(&memory) as usize, HANDLE_POOL_CAPACITY);
    assert_eq!(table.live() as usize, HANDLE_POOL_CAPACITY + 10);
    for handle in &taken {
        assert_eq!(table.state(*handle), Some(SlotState::Reserved));
    }
    for i in 0..HANDLE_POOL_CAPACITY {
        let handle = guest_handle(&memory, i);
        assert_eq!(table.state(handle), Some(SlotState::Pooled));
        assert!(!taken.contains(&handle));
    }
}

#[test]
fn guest_tampering_with_pool_entries_is_overwritten() {
    let (mut table, mut memory) = pooled_table(MAX_MODULE_HANDLES);
    let real = guest_handle(&memory, 0);
    let at = POOL_PTR as usize + 4;
    memory[at..at + 8].copy_from_slice(&[0xff; 8]);

    table.service_pool(&mut memory);
    assert_eq!(guest_handle(&memory, 0), real);
}

#[test]
fn bad_count_leaves_state_alone() {
    let (mut table, mut memory) = pooled_table(MAX_MODULE_HANDLES);
    let before = table.pooled().to_vec();

    for count in [HANDLE_POOL_CAPACITY as u32 + 1, u32::MAX] {
        set_guest_count(&mut memory, count);
        assert!(matches!(
            table.sync_pool(&memory),
            Err(PoolError::BadCount { .. })
        ));
        assert_eq!(table.pooled(), before.as_slice());

        table.service_pool(&mut memory);
        assert_eq!(guest_count(&memory) as usize, HANDLE_POOL_CAPACITY);
        assert_eq!(table.live() as usize, HANDLE_POOL_CAPACITY);
    }
}

#[test]
fn out_of_bounds_pool_does_not_panic() {
    for ptr in [
        u32::MAX,
        u32::MAX - 3,
        (memory().len() - HANDLE_POOL_LEN + 1) as u32,
    ] {
        let mut table = HandleTable::default();
        table.set_pool_ptr(Some(ptr));
        let mut memory = memory();
        assert!(matches!(
            table.sync_pool(&memory),
            Err(PoolError::OutOfBounds { .. })
        ));
        assert!(matches!(
            table.write_pool(&mut memory),
            Err(PoolError::OutOfBounds { .. })
        ));
        table.service_pool(&mut memory);
        assert!(memory.iter().all(|b| *b == 0));
    }
}

#[test]
fn no_pool_export_means_no_handles() {
    let mut table = HandleTable::default();
    let mut memory = memory();
    table.service_pool(&mut memory);
    assert_eq!(table.live(), 0);
    assert!(memory.iter().all(|b| *b == 0));
}

#[test]
fn free_bound_rejects_reserved_and_leaves_it() {
    let mut world = World::new();
    let mut table = HandleTable::default();
    let handle = reserved(&mut table);

    assert!(matches!(
        table.free_bound(handle),
        Err(HandleError::WrongState {
            state: "reserved",
            expected: "bound",
            ..
        })
    ));
    assert_eq!(table.state(handle), Some(SlotState::Reserved));
    assert_eq!(table.live(), 1);

    let entity = match table.bind_with(handle, || world.spawn_empty().id()) {
        Ok(e) => e,
        Err(e) => panic!("bind failed: {e}"),
    };
    assert!(matches!(table.free_bound(handle), Ok(e) if e == entity));
    assert_eq!(table.state(handle), None);
    assert_eq!(table.live(), 0);
    assert!(matches!(
        table.free_bound(handle),
        Err(HandleError::StaleGeneration { .. })
    ));
}

#[test]
fn bound_only_resolves_bound_slots_and_changes_nothing() {
    let mut world = World::new();
    let (mut table, mut memory) = pooled_table(MAX_MODULE_HANDLES);

    let pooled = guest_handle(&memory, 0);
    assert!(matches!(
        table.bound(pooled),
        Err(HandleError::WrongState {
            state: "pooled",
            ..
        })
    ));

    let taken = guest_take(&mut memory, 1)[0];
    assert!(table.sync_pool(&memory).is_ok());
    assert!(matches!(
        table.bound(taken),
        Err(HandleError::WrongState {
            state: "reserved",
            ..
        })
    ));

    let entity = match table.bind_with(taken, || world.spawn_empty().id()) {
        Ok(e) => e,
        Err(e) => panic!("bind failed: {e}"),
    };
    let live = table.live();
    assert!(matches!(table.bound(taken), Ok(e) if e == entity));
    assert_eq!(table.state(taken), Some(SlotState::Bound(entity)));
    assert_eq!(table.live(), live);

    assert!(matches!(
        table.bound(Handle {
            generation: 4,
            ..taken
        }),
        Err(HandleError::StaleGeneration { .. })
    ));
    assert!(matches!(
        table.bound(Handle {
            slot: 9_999,
            generation: 0,
        }),
        Err(HandleError::UnknownSlot { .. })
    ));

    assert!(table.free_bound(taken).is_ok());
    assert!(matches!(
        table.bound(taken),
        Err(HandleError::StaleGeneration { .. })
    ));
}
