//! MIRROR queries against a byte vector guest: header checks, reserve, sync,
//! writeback, and DIRECT on the same query.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]
#![allow(clippy::type_complexity, reason = "one-off tables of test cases")]

use bevy::ecs::world::World;
use terobit_v1_abi::ecs::{
    components::{
        color::{self, COLOR_COMPONENT_ID},
        mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID},
    },
    direct::{
        ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT, DIRECT_ROW_GONE, QueryTerm,
    },
    mirror::{
        MIRROR_BAD_HEADER, MIRROR_FLAG_RESYNCED, MIRROR_NO_ROW, MIRROR_RESERVE_FAILED,
        MIRROR_TOO_MANY_BYTES, MIRROR_TOO_MANY_ROWS, MirrorColumn, MirrorHeader,
    },
};

use super::*;
use crate::{
    commands::util::decode_components::ComponentKind,
    direct::{self, Access},
    mirror::{
        MirrorRegistry, ModuleView, ReserveTrapped,
        journal::ModuleStructureLog,
        layout::mirror_bytes,
        sync_mirror, sync_mirrors,
        vec_guest::{ReserveMode, VecGuest},
        writeback_mirrors,
    },
};
use runtime_consts::sandbox::MAX_MIRROR_JOURNAL;

/// Guest memory below this is left alone by the mirrors.
pub(super) const START: usize = 256;

pub(super) fn register(h: &mut Harness, list: &[(u32, u32)]) -> u32 {
    let terms: Vec<QueryTerm> = list
        .iter()
        .map(|&(access, component)| QueryTerm { access, component })
        .collect();
    match h.state.queries.register(bytemuck::cast_slice(&terms)) {
        Ok(id) => id,
        Err(e) => panic!("register {list:?}: {e}"),
    }
}

/// Registers `list` as a query and mirrors it in `guest`.
pub(super) fn mirror(h: &mut Harness, guest: &mut VecGuest, list: &[(u32, u32)]) -> u32 {
    let q = register(h, list);
    let terms: Vec<(Access, ComponentKind)> = h
        .state
        .queries
        .terms(q)
        .map_or_else(|| panic!("query {q} has no terms"), <[_]>::to_vec);
    let header = guest.add_mirror(q, &terms);
    h.state.mirrors.register(q, header);
    q
}

pub(super) fn sync_with(h: &mut Harness, guest: &mut VecGuest) -> Result<(), ReserveTrapped> {
    let HostState {
        id,
        handles,
        queries,
        mirrors,
        ..
    } = &mut h.state;
    let view = ModuleView {
        module: *id,
        table: handles,
        queries,
    };
    sync_mirrors(&mut h.world, &view, mirrors, guest, false)
}

pub(super) fn sync(h: &mut Harness, guest: &mut VecGuest) {
    if let Err(e) = sync_with(h, guest) {
        panic!("sync trapped: {e}");
    }
}

pub(super) fn writeback(h: &mut Harness, guest: &mut VecGuest) {
    let HostState {
        id,
        handles,
        queries,
        mirrors,
        ..
    } = &mut h.state;
    let view = ModuleView {
        module: *id,
        table: handles,
        queries,
    };
    writeback_mirrors(&mut h.world, &view, mirrors, &mut guest.memory, false);
}

pub(super) fn stats(h: &Harness, q: u32) -> crate::mirror::SyncStats {
    h.state.mirrors().get(q).map_or_else(
        || panic!("query {q} isn't mirrored"),
        super::super::mirror::Mirror::stats,
    )
}

fn at(translation: [f32; 3]) -> transform::Transform {
    transform::Transform {
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

/// `n` entities with a transform at `(i, 0, 0)`, in spawn order.
fn spawn_row(h: &mut Harness, n: usize) -> Vec<(Handle, Entity)> {
    (0..n)
        .map(|i| h.spawn(&transform_component_at([i as f32, 0.0, 0.0])))
        .collect()
}

/// Row of `handle` in the guest's handle column.
pub(super) fn row_of(guest: &VecGuest, q: u32, handle: Handle) -> Option<u32> {
    guest
        .handles(q)
        .iter()
        .position(|h| *h == handle)
        .map(|r| r as u32)
}

/// The guest's view of each handle's transform x, sorted by handle slot.
fn xs(guest: &VecGuest, q: u32) -> Vec<(u32, f32)> {
    let mut out: Vec<(u32, f32)> = guest
        .handles(q)
        .iter()
        .enumerate()
        .map(|(row, h)| {
            let t: transform::Transform = guest.value(q, 0, row as u32);
            (h.slot, t.translation[0])
        })
        .collect();
    out.sort_by_key(|(slot, _)| *slot);
    out
}

#[test]
fn first_sync_reserves_and_copies_every_row() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 5);
    let q = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);

    sync(&mut h, &mut g);
    let header = g.header(q);
    assert_eq!(header.len, 5);
    assert_eq!(header.sync_code, 0);
    assert_eq!(header.flags, MIRROR_FLAG_RESYNCED);
    assert_eq!((header.added, header.removed), (5, 0));
    assert_eq!(header.capacity, 5);
    assert_eq!(g.reserves, 1);
    // first sync rows are in slot order
    let mut expected: Vec<Handle> = spawned.iter().map(|(h, _)| *h).collect();
    expected.sort_by_key(|h| h.slot);
    assert_eq!(g.handles(q), expected);
    for (handle, entity) in &spawned {
        let row = row_of(&g, q, *handle).unwrap_or(u32::MAX);
        let t: transform::Transform = g.value(q, 0, row);
        assert_eq!(Some(t.translation), translation(&h.world, *entity));
    }
    assert_eq!(stats(&h, q).copied, 5);

    // nothing changed: nothing copied, no reserve
    sync(&mut h, &mut g);
    assert_eq!(stats(&h, q).copied, 0);
    assert!(!stats(&h, q).full);
    assert_eq!(g.header(q).flags, 0);
    assert_eq!(g.reserves, 1);
}

#[test]
fn only_changed_rows_are_copied() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 200);
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_READ, TRANSFORM_COMPONENT_ID),
            (ACCESS_WITH, TRANSFORM_COMPONENT_ID),
        ][..1],
    );
    sync(&mut h, &mut g);

    for i in [3usize, 150] {
        let (_, entity) = spawned[i];
        if let Some(mut t) = h.world.get_mut::<Transform>(entity) {
            t.translation.y = 9.0;
        }
    }
    // a host entity with a transform doesn't count
    let host = h.world.spawn(Transform::default()).id();
    h.world
        .entity_mut(host)
        .insert(Transform::from_xyz(1.0, 1.0, 1.0));

    sync(&mut h, &mut g);
    assert_eq!(stats(&h, q).copied, 2);
    for i in [3usize, 150] {
        let row = row_of(&g, q, spawned[i].0).unwrap_or(u32::MAX);
        let t: transform::Transform = g.value(q, 0, row);
        assert_eq!(t.translation[1], 9.0);
    }
}

#[test]
fn structural_changes_move_rows_in_and_out() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 4);
    let mesh = component(
        MESH_COMPONENT_ID,
        mesh::Mesh {
            shape: MESH_SHAPE_CUBOID,
            size: [1.0; 3],
        },
    );
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_READ, TRANSFORM_COMPONENT_ID),
            (ACCESS_WITH, MESH_COMPONENT_ID),
        ],
    );
    sync(&mut h, &mut g);
    assert_eq!(g.header(q).len, 0);

    // insert a mesh on three: they move in
    for (handle, _) in &spawned[..3] {
        assert_eq!(h.apply(&[insert_record(*handle, &mesh)]), CommandStatus::OK);
    }
    sync(&mut h, &mut g);
    assert_eq!((g.header(q).len, g.header(q).added), (3, 3));
    assert_eq!(xs(&g, q).len(), 3);

    // a spawn with both moves in; a host despawn, the module's own despawn
    // and a removed mesh move out
    let mut both = transform_component_at([7.0, 0.0, 0.0]);
    both.extend_from_slice(&mesh);
    let (late, _) = h.spawn(&both);
    h.world.despawn(spawned[0].1);
    assert_eq!(h.apply(&[despawn_record(spawned[1].0)]), CommandStatus::OK);
    assert_eq!(
        h.apply(&[remove_record(spawned[2].0, &[MESH_COMPONENT_ID])]),
        CommandStatus::OK
    );
    sync(&mut h, &mut g);
    let header = g.header(q);
    assert_eq!((header.len, header.added, header.removed), (1, 1, 3));
    assert_eq!(header.flags, 0);
    assert_eq!(g.handles(q), vec![late]);
    assert_eq!(xs(&g, q), vec![(late.slot, 7.0)]);
    // the host's rows match the guest's
    let host_rows: Vec<Handle> = h
        .state
        .mirrors()
        .get(q)
        .map_or_default(|m| m.rows().iter().map(|(h, _)| *h).collect());
    assert_eq!(host_rows, vec![late]);
}

#[test]
fn swap_remove_moves_the_last_row_with_its_values() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 6);
    let q = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);
    let before = xs(&g, q);

    // remove a row in the middle: the last row takes its place
    let victim = g.handles(q)[1];
    let victim_entity = spawned.iter().find(|(h, _)| *h == victim).map(|(_, e)| *e);
    if let Some(e) = victim_entity {
        h.world.despawn(e);
    }
    let last = g.handles(q)[5];
    sync(&mut h, &mut g);

    assert_eq!(g.header(q).len, 5);
    assert_eq!(g.handles(q)[1], last);
    let after = xs(&g, q);
    let expected: Vec<(u32, f32)> = before
        .into_iter()
        .filter(|(s, _)| *s != victim.slot)
        .collect();
    assert_eq!(after, expected);
}

#[test]
fn journal_overflow_falls_back_to_a_full_resync() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 3);
    let q = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);

    let module = h.state.id();
    let other = h.world.spawn_empty().id();
    if let Some(mut log) = h.world.get_resource_mut::<ModuleStructureLog>() {
        for _ in 0..=MAX_MIRROR_JOURNAL {
            log.touch(module, other);
        }
    }
    sync(&mut h, &mut g);
    assert!(stats(&h, q).full);
    assert_eq!(g.header(q).flags, MIRROR_FLAG_RESYNCED);
    assert_eq!(g.header(q).len, 3);
    assert_eq!(stats(&h, q).copied, 3);
}

#[test]
fn bad_headers_are_rejected_and_nothing_else_is_touched() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 3);
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_READ, MESH_COMPONENT_ID),
        ][..1],
    );
    sync(&mut h, &mut g);
    let good = g.header(q);
    let good_column = g.column(q, 0);
    let end = g.memory.len() as u32;

    let cases: Vec<(&str, Box<dyn Fn(&mut VecGuest)>)> = vec![
        (
            "term count",
            Box::new(move |g| {
                g.set_header(
                    q,
                    MirrorHeader {
                        term_count: 2,
                        ..good
                    },
                );
            }),
        ),
        (
            "handles out of bounds",
            Box::new(move |g| {
                g.set_header(
                    q,
                    MirrorHeader {
                        handles_ptr: end - 8,
                        ..good
                    },
                );
            }),
        ),
        (
            "capacity past memory",
            Box::new(move |g| {
                g.set_header(
                    q,
                    MirrorHeader {
                        capacity: u32::MAX,
                        ..good
                    },
                );
            }),
        ),
        (
            "column overlaps the handles",
            Box::new(move |g| {
                g.set_column(
                    q,
                    0,
                    MirrorColumn {
                        data_ptr: good.handles_ptr + 8,
                        ..good_column
                    },
                );
            }),
        ),
        (
            "bitset overlaps the header",
            Box::new(move |g| {
                g.set_column(
                    q,
                    0,
                    MirrorColumn {
                        dirty_ptr: g.header_ptr(q) + 4,
                        ..good_column
                    },
                );
            }),
        ),
        (
            "column past the end",
            Box::new(move |g| {
                g.set_column(
                    q,
                    0,
                    MirrorColumn {
                        data_ptr: u32::MAX - 4,
                        ..good_column
                    },
                );
            }),
        ),
    ];
    for (name, break_it) in cases {
        let before_world = translation(
            &h.world,
            h.state
                .mirrors()
                .get(q)
                .map_or(Entity::PLACEHOLDER, |m| m.rows()[0].1),
        );
        break_it(&mut g);
        // the guest marks a row dirty with a bad value too
        let snapshot = g.memory.clone();
        sync(&mut h, &mut g);
        let header = g.header(q);
        assert_eq!(header.sync_code, MIRROR_BAD_HEADER, "{name}");
        writeback(&mut h, &mut g);
        assert_eq!(g.header(q).writeback_code, MIRROR_BAD_HEADER, "{name}");
        // only the HOST fields of the header changed
        let hp = g.header_ptr(q) as usize;
        let mut expected = snapshot;
        expected[hp + 16..hp + 52].copy_from_slice(&g.memory[hp + 16..hp + 52]);
        assert!(
            expected == g.memory,
            "{name}: bytes outside the host fields changed"
        );
        let after_world = translation(
            &h.world,
            h.state
                .mirrors()
                .get(q)
                .map_or(Entity::PLACEHOLDER, |m| m.rows()[0].1),
        );
        assert_eq!(before_world, after_world, "{name}");

        // repair: the next sync resyncs everything
        g.set_header(q, good);
        g.set_column(q, 0, good_column);
        sync(&mut h, &mut g);
        assert_eq!(g.header(q).sync_code, 0, "{name}");
        assert_eq!(g.header(q).flags, MIRROR_FLAG_RESYNCED, "{name}");
        assert_eq!(g.header(q).len, 3, "{name}");
    }

    // a header pointer past memory: no write, no panic
    h.state.mirrors.register(q, u32::MAX - 10);
    sync(&mut h, &mut g);
    writeback(&mut h, &mut g);
}

#[test]
fn a_header_moved_between_calls_is_resynced() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 3);
    let q = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);

    // the guest moves its column somewhere fresh (as after its own realloc)
    let fresh = g.memory.len() as u32;
    g.memory.resize(fresh as usize + 3 * 40, 0);
    let column = g.column(q, 0);
    g.set_column(
        q,
        0,
        MirrorColumn {
            data_ptr: fresh,
            ..column
        },
    );
    sync(&mut h, &mut g);
    assert!(stats(&h, q).full);
    assert_eq!(
        xs(&g, q).iter().map(|(_, x)| *x).collect::<Vec<_>>(),
        [0.0, 1.0, 2.0]
    );
}

#[test]
fn reserve_grows_and_failures_are_reported() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 2);
    let q = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);

    for (mode, code) in [
        (ReserveMode::Refuse, MIRROR_RESERVE_FAILED),
        (ReserveMode::Lie, MIRROR_RESERVE_FAILED),
        (ReserveMode::Missing, MIRROR_RESERVE_FAILED),
    ] {
        g.mode = mode;
        sync(&mut h, &mut g);
        assert_eq!(
            (g.header(q).sync_code, g.header(q).len),
            (code, 0),
            "{mode:?}"
        );
    }

    g.mode = ReserveMode::Grow;
    sync(&mut h, &mut g);
    assert_eq!((g.header(q).sync_code, g.header(q).len), (0, 2));
    // more rows than capacity: grows again, rewrites everything
    spawn_row(&mut h, 3);
    let reserves = g.reserves;
    sync(&mut h, &mut g);
    assert_eq!(g.reserves, reserves + 1);
    assert_eq!(g.header(q).capacity, 5);
    assert_eq!(g.header(q).len, 5);
    assert!(stats(&h, q).full);

    // a trap comes back as an error, for the caller to poison the module
    spawn_row(&mut h, 1);
    g.mode = ReserveMode::Trap;
    assert!(sync_with(&mut h, &mut g).is_err());
}

#[test]
fn the_caps_fail_the_sync_without_calling_reserve() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 5);
    let q = register(&mut h, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    let terms = h.state.queries.terms(q).map_or_default(<[_]>::to_vec);
    let header = g.add_mirror(q, &terms);

    h.state.mirrors = MirrorRegistry::with_limits(4, u64::MAX);
    h.state.mirrors.register(q, header);
    sync(&mut h, &mut g);
    assert_eq!(
        (g.header(q).sync_code, g.header(q).len),
        (MIRROR_TOO_MANY_ROWS, 0)
    );
    assert_eq!(g.reserves, 0);

    h.state.mirrors = MirrorRegistry::with_limits(100, mirror_bytes(&terms, 5) - 1);
    h.state.mirrors.register(q, header);
    sync(&mut h, &mut g);
    assert_eq!(
        (g.header(q).sync_code, g.header(q).len),
        (MIRROR_TOO_MANY_BYTES, 0)
    );
    assert_eq!(g.reserves, 0);

    // the byte cap counts every mirror of the module
    let q2 = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    let terms2 = h.state.queries.terms(q2).map_or_default(<[_]>::to_vec);
    let header2 = g.add_mirror(q2, &terms2);
    let room = mirror_bytes(&terms, 5) + mirror_bytes(&terms2, 5);
    h.state.mirrors = MirrorRegistry::with_limits(100, room - 1);
    h.state.mirrors.register(q, header);
    h.state.mirrors.register(q2, header2);
    sync(&mut h, &mut g);
    assert_eq!(g.header(q).sync_code, 0);
    assert_eq!(g.header(q2).sync_code, MIRROR_TOO_MANY_BYTES);
}

#[test]
fn writeback_applies_dirty_rows_and_stamps_ticks() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 3);
    let q = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);
    let target = spawned[1];
    let row = row_of(&g, q, target.0).unwrap_or(u32::MAX);
    let untouched = spawned[2];
    let untouched_row = row_of(&g, q, untouched.0).unwrap_or(u32::MAX);

    // a dirty row, and a clean row whose bytes the guest also changed
    g.set_value(q, 0, row, at([5.0, 6.0, 7.0]), true);
    g.set_value(q, 0, untouched_row, at([9.0, 9.0, 9.0]), false);
    let before = h
        .world
        .entity(target.1)
        .get_change_ticks::<Transform>()
        .map(|t| t.changed);
    writeback(&mut h, &mut g);

    let header = g.header(q);
    assert_eq!(
        (
            header.writeback_code,
            header.written,
            header.rejected,
            header.first_bad_row
        ),
        (0, 1, 0, MIRROR_NO_ROW)
    );
    assert_eq!(translation(&h.world, target.1), Some([5.0, 6.0, 7.0]));
    assert_eq!(translation(&h.world, untouched.1), Some([2.0, 0.0, 0.0]));
    let after = h
        .world
        .entity(target.1)
        .get_change_ticks::<Transform>()
        .map(|t| t.changed);
    assert_ne!(before, after);
    assert!(g.dirty(q, 0).iter().all(|w| *w == 0), "bits are cleared");

    // not echoed back: the next sync copies nothing, so the guest's edit to
    // the clean row stays until that row changes
    sync(&mut h, &mut g);
    assert_eq!(stats(&h, q).copied, 0);
    let clean: transform::Transform = g.value(q, 0, untouched_row);
    assert_eq!(clean.translation, [9.0, 9.0, 9.0]);
}

#[test]
fn bad_dirty_rows_are_rejected_and_counted() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 4);
    let q = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);
    let rows: Vec<u32> = spawned
        .iter()
        .map(|(handle, _)| row_of(&g, q, *handle).unwrap_or(u32::MAX))
        .collect();

    let nan = at([f32::NAN, 0.0, 0.0]);
    let zero_quat = transform::Transform {
        rotation: [0.0; 4],
        ..at([0.0; 3])
    };
    g.set_value(q, 0, rows[0], nan, true);
    g.set_value(q, 0, rows[1], at([1.0, 1.0, 1.0]), true);
    g.set_value(q, 0, rows[2], zero_quat, true);
    // a dirty bit past `len` is ignored
    g.mark(q, 0, 4);
    writeback(&mut h, &mut g);

    let header = g.header(q);
    assert_eq!((header.written, header.rejected), (1, 2));
    assert_eq!(header.first_bad_row, rows[0].min(rows[2]));
    assert_eq!(header.writeback_code, DIRECT_BAD_COMPONENT);
    assert_eq!(translation(&h.world, spawned[1].1), Some([1.0, 1.0, 1.0]));
    assert_eq!(translation(&h.world, spawned[0].1), Some([0.0, 0.0, 0.0]));
    assert!(g.dirty(q, 0).iter().all(|w| *w == 0));
}

#[test]
fn a_dirty_row_whose_entity_went_away_is_rejected() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 2);
    let q = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);
    let row = row_of(&g, q, spawned[0].0).unwrap_or(u32::MAX);
    h.world.despawn(spawned[0].1);
    g.set_value(q, 0, row, at([1.0; 3]), true);
    writeback(&mut h, &mut g);
    let header = g.header(q);
    assert_eq!(
        (header.rejected, header.writeback_code),
        (1, DIRECT_ROW_GONE)
    );
}

#[test]
fn read_and_with_columns_are_never_written_back() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let mut components = transform_component();
    components.extend(component(
        COLOR_COMPONENT_ID,
        color::Color { rgba: [1.0; 4] },
    ));
    let (_, entity) = h.spawn(&components);
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_READ, TRANSFORM_COMPONENT_ID),
            (ACCESS_WITH, COLOR_COMPONENT_ID),
        ],
    );
    sync(&mut h, &mut g);
    // a Read column has no bitset; scribble its data and point nothing at it
    g.set_value(q, 0, 0, at([4.0; 3]), false);
    g.set_value(q, 1, 0, color::Color { rgba: [0.0; 4] }, false);
    writeback(&mut h, &mut g);
    assert_eq!(g.header(q).written, 0);
    assert_eq!(translation(&h.world, entity), Some([1.0, 2.0, 3.0]));

    // a host change overwrites the guest's edit on the next sync
    if let Some(mut t) = h.world.get_mut::<Transform>(entity) {
        t.translation.x = 8.0;
    }
    sync(&mut h, &mut g);
    let t: transform::Transform = g.value(q, 0, 0);
    assert_eq!(t.translation, [8.0, 2.0, 3.0]);
}

#[test]
fn another_mirrors_writeback_is_copied_into_this_one() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let (_, entity) = h.spawn(&transform_component());
    let writer = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    let reader = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);

    g.set_value(writer, 0, 0, at([3.0; 3]), true);
    writeback(&mut h, &mut g);
    sync(&mut h, &mut g);
    let seen: transform::Transform = g.value(reader, 0, 0);
    assert_eq!(seen.translation, [3.0; 3]);
    assert_eq!(stats(&h, writer).copied, 0);
    assert_eq!(translation(&h.world, entity), Some([3.0; 3]));
}

#[test]
fn direct_and_mirror_on_the_same_query() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 2);
    let q = mirror(&mut h, &mut g, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    sync(&mut h, &mut g);
    let rows: Vec<u32> = spawned
        .iter()
        .map(|(handle, _)| row_of(&g, q, *handle).unwrap_or(u32::MAX))
        .collect();

    // DIRECT binds the same query; its rows are in slot order too
    {
        let HostState {
            id,
            handles,
            queries,
            ..
        } = &mut h.state;
        assert_eq!(
            direct::bind(queries, &mut h.world, *id, handles, q as i32).ok(),
            Some(2)
        );
    }
    let direct_set = |h: &mut Harness, row: u32, value: transform::Transform| {
        let mut memory = vec![0u8; 64];
        memory[..40].copy_from_slice(bytemuck::bytes_of(&value));
        let code = direct::code(
            "set",
            direct::set(
                &h.state.queries,
                &mut h.world,
                &h.state.handles,
                &memory,
                q as i32,
                row as i32,
                TRANSFORM_COMPONENT_ID as i32,
                0,
                40,
            ),
        );
        assert_eq!(code, 0);
    };
    let direct_row = |handle: Handle| -> u32 {
        // DIRECT rows are in slot order
        let mut slots: Vec<Handle> = spawned.iter().map(|(h, _)| *h).collect();
        slots.sort_by_key(|h| h.slot);
        slots
            .iter()
            .position(|h| *h == handle)
            .unwrap_or(usize::MAX) as u32
    };

    // both write the first entity: MIRROR runs last and wins
    direct_set(&mut h, direct_row(spawned[0].0), at([1.0; 3]));
    g.set_value(q, 0, rows[0], at([2.0; 3]), true);
    // DIRECT alone writes the second
    direct_set(&mut h, direct_row(spawned[1].0), at([5.0; 3]));
    writeback(&mut h, &mut g);
    assert_eq!(translation(&h.world, spawned[0].1), Some([2.0; 3]));
    assert_eq!(translation(&h.world, spawned[1].1), Some([5.0; 3]));

    // the next sync brings DIRECT's write in, and not MIRROR's own
    sync(&mut h, &mut g);
    assert_eq!(stats(&h, q).copied, 1);
    let second: transform::Transform = g.value(q, 0, rows[1]);
    assert_eq!(second.translation, [5.0; 3]);
}

#[test]
fn registering_syncs_one_mirror_and_leaves_the_journal() {
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    spawn_row(&mut h, 2);
    let q = mirror(&mut h, &mut g, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    let HostState {
        id,
        handles,
        queries,
        mirrors,
        ..
    } = &mut h.state;
    let view = ModuleView {
        module: *id,
        table: handles,
        queries,
    };
    let result = sync_mirror(&mut h.world, &view, mirrors, q, &mut g);
    assert!(matches!(result, Ok(Ok(()))));
    assert_eq!(g.header(q).len, 2);
    // the spawns' journal entries are still there for the next stage
    let left = h
        .world
        .get_resource_mut::<ModuleStructureLog>()
        .map(|mut log| log.take(*id).entities.len());
    assert!(left.is_some_and(|n| n > 0));
}

#[test]
fn random_guest_scribbles_never_panic() {
    let mut seed: u32 = 0x2545_f491;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut h = Harness::new();
    let mut g = VecGuest::new(START);
    let spawned = spawn_row(&mut h, 20);
    let _q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_READ, MESH_COMPONENT_ID),
        ][..1],
    );
    sync(&mut h, &mut g);
    let len = g.memory.len();
    for i in 0..3_000 {
        // scribble anywhere in the mirror's memory, header included
        for _ in 0..(next() % 8) {
            let at = START + (next() as usize % (len - START));
            g.memory[at] = next() as u8;
        }
        if i % 7 == 0 {
            h.world
                .despawn(spawned[(next() as usize) % spawned.len()].1);
        }
        if next() % 2 == 0 {
            sync(&mut h, &mut g);
        } else {
            writeback(&mut h, &mut g);
        }
    }
    let _: &World = &h.world;
}
