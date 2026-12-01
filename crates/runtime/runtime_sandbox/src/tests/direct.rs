//! DIRECT queries driven through the same functions the crosspoints call:
//! registration, binding, every access call, and their bounds.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use terobit_v1_abi::{
    ecs::{
        components::{
            camera::{self, CAMERA_COMPONENT_ID},
            color::{self, COLOR_COMPONENT_ID},
            light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
            mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_SPHERE},
        },
        direct::{
            ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT, DIRECT_BAD_LENGTH,
            DIRECT_BAD_TERM, DIRECT_CONFLICTING_ACCESS, DIRECT_DUPLICATE_COMPONENT,
            DIRECT_NOT_IN_QUERY, DIRECT_NOT_WRITABLE, DIRECT_OK, DIRECT_OUT_OF_BOUNDS,
            DIRECT_RANGE_TOO_LARGE, DIRECT_ROW_GONE, DIRECT_ROW_OUT_OF_RANGE, DIRECT_STALE_VIEW,
            DIRECT_TOO_MANY_QUERIES, DIRECT_UNKNOWN_COMPONENT, DIRECT_UNKNOWN_QUERY,
            MAX_MODULE_QUERIES, MAX_QUERY_TERMS, MAX_RANGE_ROWS, QueryTerm,
        },
    },
    handles::HANDLE_LEN,
};

use super::*;
use crate::{direct, owned::ModuleOwned};

/// Guest scratch memory the calls read and write.
const SCRATCH_LEN: usize = 64 * 1024;

fn terms(list: &[(u32, u32)]) -> Vec<u8> {
    let terms: Vec<QueryTerm> = list
        .iter()
        .map(|&(access, component)| QueryTerm { access, component })
        .collect();
    bytemuck::cast_slice(&terms).to_vec()
}

pub(super) fn register(h: &mut Harness, list: &[(u32, u32)]) -> i32 {
    direct::code(
        "query_register",
        h.state.queries.register(&terms(list)).map(|id| id as i32),
    )
}

pub(super) fn bind(h: &mut Harness, query: i32) -> i32 {
    let HostState {
        id,
        handles,
        queries,
        ..
    } = &mut h.state;
    direct::code(
        "view_bind",
        direct::bind(queries, &mut h.world, *id, handles, query),
    )
}

fn row_handle(h: &Harness, memory: &mut [u8], view: i32, row: i32, ptr: i32) -> i32 {
    direct::code(
        "row_handle",
        direct::row_handle(&h.state.queries, memory, view, row, ptr),
    )
}

#[allow(clippy::too_many_arguments)]
fn get_range(
    h: &Harness,
    memory: &mut [u8],
    view: i32,
    component: u32,
    first: i32,
    count: i32,
    ptr: i32,
    len: i32,
) -> i32 {
    direct::code(
        "get_range",
        direct::get_range(
            &h.state.queries,
            &h.world,
            &h.state.handles,
            memory,
            view,
            component as i32,
            first,
            count,
            ptr,
            len,
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn set_range(
    h: &mut Harness,
    memory: &[u8],
    view: i32,
    component: u32,
    first: i32,
    count: i32,
    ptr: i32,
    len: i32,
) -> i32 {
    direct::code(
        "set_range",
        direct::set_range(
            &h.state.queries,
            &mut h.world,
            &h.state.handles,
            memory,
            view,
            component as i32,
            first,
            count,
            ptr,
            len,
        ),
    )
}

pub(super) fn get(
    h: &Harness,
    memory: &mut [u8],
    view: i32,
    row: i32,
    component: u32,
    ptr: i32,
    len: i32,
) -> i32 {
    direct::code(
        "get",
        direct::get(
            &h.state.queries,
            &h.world,
            &h.state.handles,
            memory,
            view,
            row,
            component as i32,
            ptr,
            len,
        ),
    )
}

pub(super) fn set(
    h: &mut Harness,
    memory: &[u8],
    view: i32,
    row: i32,
    component: u32,
    ptr: i32,
    len: i32,
) -> i32 {
    direct::code(
        "set",
        direct::set(
            &h.state.queries,
            &mut h.world,
            &h.state.handles,
            memory,
            view,
            row,
            component as i32,
            ptr,
            len,
        ),
    )
}

/// Reads one component of one row as `T`, or the error code.
pub(super) fn read<T: bytemuck::Pod>(
    h: &Harness,
    view: i32,
    row: i32,
    component: u32,
) -> Result<T, i32> {
    let mut memory = vec![0u8; SCRATCH_LEN];
    let len = size_of::<T>();
    match get(h, &mut memory, view, row, component, 16, len as i32) {
        DIRECT_OK => Ok(bytemuck::pod_read_unaligned(&memory[16..16 + len])),
        code => Err(code),
    }
}

/// Writes one component of one row from `value`, returning the code.
pub(super) fn write<T: bytemuck::Pod>(
    h: &mut Harness,
    view: i32,
    row: i32,
    component: u32,
    value: T,
) -> i32 {
    let mut memory = vec![0u8; SCRATCH_LEN];
    let bytes = bytemuck::bytes_of(&value);
    memory[32..32 + bytes.len()].copy_from_slice(bytes);
    set(h, &memory, view, row, component, 32, bytes.len() as i32)
}

fn abi_transform(translation: [f32; 3]) -> transform::Transform {
    transform::Transform {
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 2.0, 3.0],
    }
}

const ABI_MESH: mesh::Mesh = mesh::Mesh {
    shape: MESH_SHAPE_CUBOID,
    size: [1.0, 2.0, 3.0],
};
const ABI_COLOR: color::Color = color::Color {
    rgba: [0.25, 0.5, 0.75, 1.0],
};
const ABI_CAMERA: camera::Camera = camera::Camera {
    fov_y: 1.0,
    near: 0.5,
    far: 50.0,
};
const ABI_LIGHT: light::DirectionalLight = light::DirectionalLight {
    color: [1.0, 0.5, 0.25],
    illuminance: 2_000.0,
    shadows: 1,
};

/// Spawns an entity with every component the host knows.
fn spawn_everything(h: &mut Harness) -> (Handle, Entity) {
    let mut components = component(TRANSFORM_COMPONENT_ID, abi_transform([1.0, 2.0, 3.0]));
    components.extend(component(MESH_COMPONENT_ID, ABI_MESH));
    components.extend(component(COLOR_COMPONENT_ID, ABI_COLOR));
    components.extend(component(CAMERA_COMPONENT_ID, ABI_CAMERA));
    components.extend(component(DIRECTIONAL_LIGHT_COMPONENT_ID, ABI_LIGHT));
    h.spawn(&components)
}

const ALL: [u32; 5] = [
    TRANSFORM_COMPONENT_ID,
    MESH_COMPONENT_ID,
    COLOR_COMPONENT_ID,
    CAMERA_COMPONENT_ID,
    DIRECTIONAL_LIGHT_COMPONENT_ID,
];

#[test]
fn register_accepts_good_term_lists_and_finds_them_again() {
    let mut h = Harness::new();
    let a = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    let b = register(
        &mut h,
        &[
            (ACCESS_WITH, MESH_COMPONENT_ID),
            (ACCESS_READ, COLOR_COMPONENT_ID),
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
        ],
    );
    let empty = register(&mut h, &[]);
    assert_eq!((a, b, empty), (0, 1, 2));

    // the same list is the same query
    assert_eq!(
        register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]),
        a
    );
    assert_eq!(h.state.queries().len(), 3);
}

#[test]
fn register_rejects_bad_term_lists() {
    let mut h = Harness::new();
    let cases: &[(&[(u32, u32)], i32)] = &[
        (&[(3, TRANSFORM_COMPONENT_ID)], DIRECT_BAD_TERM),
        (&[(u32::MAX, TRANSFORM_COMPONENT_ID)], DIRECT_BAD_TERM),
        (&[(ACCESS_READ, 0)], DIRECT_UNKNOWN_COMPONENT),
        (&[(ACCESS_READ, 0xbeef)], DIRECT_UNKNOWN_COMPONENT),
        (
            &[
                (ACCESS_READ, MESH_COMPONENT_ID),
                (ACCESS_READ, MESH_COMPONENT_ID),
            ],
            DIRECT_DUPLICATE_COMPONENT,
        ),
        (
            &[
                (ACCESS_WITH, MESH_COMPONENT_ID),
                (ACCESS_WRITE, MESH_COMPONENT_ID),
            ],
            DIRECT_DUPLICATE_COMPONENT,
        ),
        (
            &[
                (ACCESS_READ, MESH_COMPONENT_ID),
                (ACCESS_WRITE, MESH_COMPONENT_ID),
            ],
            DIRECT_CONFLICTING_ACCESS,
        ),
        (
            &[
                (ACCESS_WRITE, COLOR_COMPONENT_ID),
                (ACCESS_WITH, MESH_COMPONENT_ID),
                (ACCESS_READ, COLOR_COMPONENT_ID),
            ],
            DIRECT_CONFLICTING_ACCESS,
        ),
    ];
    for (list, code) in cases {
        assert_eq!(register(&mut h, list), *code, "{list:?}");
    }

    let torn = &terms(&[(ACCESS_READ, TRANSFORM_COMPONENT_ID)])[..7];
    let too_many = terms(&vec![
        (ACCESS_WITH, TRANSFORM_COMPONENT_ID);
        MAX_QUERY_TERMS + 1
    ]);
    for bytes in [torn, &too_many[..]] {
        let result = h.state.queries.register(bytes).map(|id| id as i32);
        assert_eq!(direct::code("query_register", result), DIRECT_BAD_LENGTH);
    }

    // from guest memory: bad lengths and pointers
    let memory = vec![0u8; 64];
    for (ptr, len, code) in [
        (0, -8, DIRECT_BAD_LENGTH),
        (60, 8, DIRECT_OUT_OF_BOUNDS),
        (-1, 8, DIRECT_OUT_OF_BOUNDS),
        (i32::MAX, 8, DIRECT_OUT_OF_BOUNDS),
        (0, i32::MAX, DIRECT_BAD_LENGTH),
    ] {
        let result = direct::register(&mut h.state.queries, &memory, ptr, len);
        assert_eq!(direct::code("query_register", result), code, "{ptr} {len}");
    }
    assert!(h.state.queries().is_empty());
}

#[test]
fn register_caps_queries_per_module() {
    let mut h = Harness::new();
    // every component absent, With, Read or Write: far more than the cap
    let lists: Vec<Vec<(u32, u32)>> = (0..4u32.pow(5))
        .map(|mut n| {
            let mut list = Vec::new();
            for id in ALL {
                if n % 4 != 0 {
                    list.push((n % 4 - 1, id));
                }
                n /= 4;
            }
            list
        })
        .take(MAX_MODULE_QUERIES + 1)
        .collect();

    for (i, list) in lists[..MAX_MODULE_QUERIES].iter().enumerate() {
        assert_eq!(register(&mut h, list), i as i32);
    }
    assert_eq!(
        register(&mut h, &lists[MAX_MODULE_QUERIES]),
        DIRECT_TOO_MANY_QUERIES
    );
    // ones already registered are still found
    assert_eq!(register(&mut h, &lists[7]), 7);
}

#[test]
fn bind_matches_only_this_modules_entities_with_the_components() {
    let mut h = Harness::new();
    let mesh = component(MESH_COMPONENT_ID, ABI_MESH);
    let mut both = transform_component();
    both.extend_from_slice(&mesh);
    let (only_transform, _) = h.spawn(&transform_component());
    let (with_both, _) = h.spawn(&both);
    let (only_mesh, _) = h.spawn(&mesh);
    let (bare, _) = h.spawn(&[]);

    // a host entity and another module's entity, both with a transform
    h.world.spawn(Transform::default());
    let other = Harness::new();
    h.world.spawn((
        Transform::default(),
        ModuleOwned {
            module: other.state.id(),
            handle: only_transform,
        },
    ));

    let transforms = register(&mut h, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    let meshes = register(
        &mut h,
        &[
            (ACCESS_WITH, MESH_COMPONENT_ID),
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
        ],
    );
    let everything = register(&mut h, &[]);

    assert_eq!(bind(&mut h, transforms), 2);
    assert_eq!(bind(&mut h, meshes), 1);
    assert_eq!(bind(&mut h, everything), 4);
    assert_eq!(bind(&mut h, 99), DIRECT_UNKNOWN_QUERY);
    assert_eq!(bind(&mut h, -1), DIRECT_UNKNOWN_QUERY);

    // rows come in slot order, and are the module's own handles
    let mut memory = vec![0u8; 64];
    let mut rows = Vec::new();
    for row in 0..4 {
        assert_eq!(row_handle(&h, &mut memory, everything, row, 8), DIRECT_OK);
        rows.push(Handle::from_le_bytes(
            memory[8..8 + HANDLE_LEN].try_into().unwrap_or_default(),
        ));
    }
    let mut expected = vec![only_transform, with_both, only_mesh, bare];
    expected.sort_by_key(|h| h.slot);
    assert_eq!(rows, expected);
    assert_eq!(row_handle(&h, &mut memory, meshes, 0, 8), DIRECT_OK);
    assert_eq!(&memory[8..16], &with_both.to_le_bytes());
}

#[test]
fn views_are_stale_after_a_buffer_is_applied() {
    let mut h = Harness::new();
    let (handle, _) = h.spawn(&transform_component());
    let q = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);
    assert!(read::<transform::Transform>(&h, q, 0, TRANSFORM_COMPONENT_ID).is_ok());

    // the flush and end of stage paths both go through here
    assert_eq!(
        h.apply(&[insert_record(handle, &transform_component_at([7.0; 3]))]),
        CommandStatus::OK
    );
    assert!(!h.state.queries().has_views());
    let mut memory = vec![0u8; 64];
    assert_eq!(
        read::<transform::Transform>(&h, q, 0, TRANSFORM_COMPONENT_ID),
        Err(DIRECT_STALE_VIEW)
    );
    assert_eq!(
        write(
            &mut h,
            q,
            0,
            TRANSFORM_COMPONENT_ID,
            abi_transform([0.0; 3])
        ),
        DIRECT_STALE_VIEW
    );
    assert_eq!(row_handle(&h, &mut memory, q, 0, 0), DIRECT_STALE_VIEW);

    // bound again, it sees the new value
    assert_eq!(bind(&mut h, q), 1);
    assert_eq!(
        read::<transform::Transform>(&h, q, 0, TRANSFORM_COMPONENT_ID).map(|t| t.translation),
        Ok([7.0; 3])
    );
}

#[test]
fn get_round_trips_every_component() {
    let mut h = Harness::new();
    spawn_everything(&mut h);
    let list: Vec<(u32, u32)> = ALL.iter().map(|id| (ACCESS_WRITE, *id)).collect();
    let q = register(&mut h, &list);
    assert_eq!(bind(&mut h, q), 1);

    assert_eq!(
        read(&h, q, 0, TRANSFORM_COMPONENT_ID),
        Ok(abi_transform([1.0, 2.0, 3.0]))
    );
    assert_eq!(read(&h, q, 0, MESH_COMPONENT_ID), Ok(ABI_MESH));
    assert_eq!(read(&h, q, 0, COLOR_COMPONENT_ID), Ok(ABI_COLOR));
    assert_eq!(read(&h, q, 0, CAMERA_COMPONENT_ID), Ok(ABI_CAMERA));
    assert_eq!(
        read(&h, q, 0, DIRECTIONAL_LIGHT_COMPONENT_ID),
        Ok(ABI_LIGHT)
    );

    // and what is set comes back
    let transform = transform::Transform {
        translation: [-4.0, 5.0, 0.5],
        rotation: [0.0, 1.0, 0.0, 0.0],
        scale: [2.0, 2.0, 2.0],
    };
    let sphere = mesh::Mesh {
        shape: MESH_SHAPE_SPHERE,
        size: [3.0, 0.0, 0.0],
    };
    let color = color::Color {
        rgba: [2.0, 0.0, 0.1, 0.5],
    };
    let camera = camera::Camera {
        fov_y: 0.5,
        near: 1.0,
        far: 2.0,
    };
    let light = light::DirectionalLight {
        color: [0.0, 0.0, 1.0],
        illuminance: 0.0,
        shadows: 0,
    };
    assert_eq!(
        write(&mut h, q, 0, TRANSFORM_COMPONENT_ID, transform),
        DIRECT_OK
    );
    assert_eq!(write(&mut h, q, 0, MESH_COMPONENT_ID, sphere), DIRECT_OK);
    assert_eq!(write(&mut h, q, 0, COLOR_COMPONENT_ID, color), DIRECT_OK);
    assert_eq!(write(&mut h, q, 0, CAMERA_COMPONENT_ID, camera), DIRECT_OK);
    assert_eq!(
        write(&mut h, q, 0, DIRECTIONAL_LIGHT_COMPONENT_ID, light),
        DIRECT_OK
    );
    assert_eq!(read(&h, q, 0, TRANSFORM_COMPONENT_ID), Ok(transform));
    assert_eq!(read(&h, q, 0, MESH_COMPONENT_ID), Ok(sphere));
    assert_eq!(read(&h, q, 0, COLOR_COMPONENT_ID), Ok(color));
    assert_eq!(read(&h, q, 0, CAMERA_COMPONENT_ID), Ok(camera));
    assert_eq!(read(&h, q, 0, DIRECTIONAL_LIGHT_COMPONENT_ID), Ok(light));
}

#[test]
fn get_reports_what_the_host_holds() {
    let mut h = Harness::new();
    let q = register(
        &mut h,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_READ, MESH_COMPONENT_ID),
        ],
    );
    // an unnormalized rotation and a sphere's unused sizes
    let mut spawned = component(
        TRANSFORM_COMPONENT_ID,
        transform::Transform {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 2.0],
            scale: [1.0; 3],
        },
    );
    spawned.extend(component(
        MESH_COMPONENT_ID,
        mesh::Mesh {
            shape: MESH_SHAPE_SPHERE,
            size: [1.0, 9.0, 9.0],
        },
    ));
    h.spawn(&spawned);
    assert_eq!(bind(&mut h, q), 1);

    assert_eq!(
        read::<transform::Transform>(&h, q, 0, TRANSFORM_COMPONENT_ID).map(|t| t.rotation),
        Ok([0.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(
        read::<mesh::Mesh>(&h, q, 0, MESH_COMPONENT_ID).map(|m| m.size),
        Ok([1.0, 0.0, 0.0])
    );
}

#[test]
fn set_validates_like_spawn_and_respects_access() {
    let mut h = Harness::new();
    let (_, entity) = spawn_everything(&mut h);
    let q = register(
        &mut h,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_WRITE, MESH_COMPONENT_ID),
            (ACCESS_READ, COLOR_COMPONENT_ID),
            (ACCESS_WITH, CAMERA_COMPONENT_ID),
        ],
    );
    assert_eq!(bind(&mut h, q), 1);
    let before = h
        .world
        .entity(entity)
        .get::<Transform>()
        .copied()
        .unwrap_or_default();

    let nan = abi_transform([f32::NAN, 0.0, 0.0]);
    let zero_quat = transform::Transform {
        rotation: [0.0; 4],
        ..abi_transform([0.0; 3])
    };
    let bad_shape = mesh::Mesh {
        shape: 7,
        size: [1.0; 3],
    };
    assert_eq!(
        write(&mut h, q, 0, TRANSFORM_COMPONENT_ID, nan),
        DIRECT_BAD_COMPONENT
    );
    assert_eq!(
        write(&mut h, q, 0, TRANSFORM_COMPONENT_ID, zero_quat),
        DIRECT_BAD_COMPONENT
    );
    assert_eq!(
        write(&mut h, q, 0, MESH_COMPONENT_ID, bad_shape),
        DIRECT_BAD_COMPONENT
    );
    assert_eq!(
        write(&mut h, q, 0, COLOR_COMPONENT_ID, ABI_COLOR),
        DIRECT_NOT_WRITABLE
    );
    assert_eq!(
        write(&mut h, q, 0, CAMERA_COMPONENT_ID, ABI_CAMERA),
        DIRECT_NOT_IN_QUERY
    );
    assert_eq!(
        write(&mut h, q, 0, DIRECTIONAL_LIGHT_COMPONENT_ID, ABI_LIGHT),
        DIRECT_NOT_IN_QUERY
    );
    assert_eq!(
        write(&mut h, q, 0, 0xbeef, ABI_LIGHT),
        DIRECT_UNKNOWN_COMPONENT
    );

    // reads: With isn't readable, Read is
    assert_eq!(
        read::<camera::Camera>(&h, q, 0, CAMERA_COMPONENT_ID),
        Err(DIRECT_NOT_IN_QUERY)
    );
    assert_eq!(read(&h, q, 0, COLOR_COMPONENT_ID), Ok(ABI_COLOR));

    // nothing was written
    assert_eq!(h.world.entity(entity).get::<Transform>(), Some(&before));
    assert_eq!(read(&h, q, 0, MESH_COMPONENT_ID), Ok(ABI_MESH));
}

#[test]
fn bad_rows_pointers_lengths_and_ranges_are_rejected() {
    let mut h = Harness::new();
    for _ in 0..3 {
        h.spawn(&transform_component());
    }
    let q = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 3);
    let size = size_of::<transform::Transform>() as i32;
    let mut memory = vec![0u8; SCRATCH_LEN];
    let end = SCRATCH_LEN as i32;
    let id = TRANSFORM_COMPONENT_ID;

    // rows
    for row in [3, -1, i32::MAX, i32::MIN] {
        assert_eq!(
            get(&h, &mut memory, q, row, id, 0, size),
            DIRECT_ROW_OUT_OF_RANGE
        );
        assert_eq!(
            set(&mut h, &memory, q, row, id, 0, size),
            DIRECT_ROW_OUT_OF_RANGE
        );
        assert_eq!(
            row_handle(&h, &mut memory, q, row, 0),
            DIRECT_ROW_OUT_OF_RANGE
        );
    }
    // views
    for view in [-1, 1, 99] {
        assert_eq!(
            get(&h, &mut memory, view, 0, id, 0, size),
            DIRECT_UNKNOWN_QUERY
        );
    }
    // pointers
    for ptr in [end - size + 1, end, -1, i32::MIN] {
        assert_eq!(
            get(&h, &mut memory, q, 0, id, ptr, size),
            DIRECT_OUT_OF_BOUNDS
        );
        assert_eq!(
            set(&mut h, &memory, q, 0, id, ptr, size),
            DIRECT_OUT_OF_BOUNDS
        );
    }
    assert_eq!(
        row_handle(&h, &mut memory, q, 0, end - 7),
        DIRECT_OUT_OF_BOUNDS
    );
    // lengths
    for len in [size - 1, size + 1, 0, -1, i32::MIN] {
        assert_eq!(get(&h, &mut memory, q, 0, id, 0, len), DIRECT_BAD_LENGTH);
        assert_eq!(set(&mut h, &memory, q, 0, id, 0, len), DIRECT_BAD_LENGTH);
    }
    // ranges
    let cap = MAX_RANGE_ROWS as i32;
    for (first, count, len, code) in [
        (0, cap + 1, (cap + 1) * size, DIRECT_RANGE_TOO_LARGE),
        (0, i32::MAX, 0, DIRECT_RANGE_TOO_LARGE),
        (0, 4, 4 * size, DIRECT_ROW_OUT_OF_RANGE),
        (2, 2, 2 * size, DIRECT_ROW_OUT_OF_RANGE),
        (3, 1, size, DIRECT_ROW_OUT_OF_RANGE),
        (i32::MAX, 1, size, DIRECT_ROW_OUT_OF_RANGE),
        (-1, 1, size, DIRECT_ROW_OUT_OF_RANGE),
        (0, -1, size, DIRECT_ROW_OUT_OF_RANGE),
        (0, 3, 2 * size, DIRECT_BAD_LENGTH),
        (0, 3, 3 * size + 1, DIRECT_BAD_LENGTH),
    ] {
        assert_eq!(
            get_range(&h, &mut memory, q, id, first, count, 0, len),
            code,
            "get_range {first} {count} {len}"
        );
        assert_eq!(
            set_range(&mut h, &memory, q, id, first, count, 0, len),
            code,
            "set_range {first} {count} {len}"
        );
    }
    assert_eq!(
        get_range(&h, &mut memory, q, id, 0, 3, end - 3 * size + 1, 3 * size),
        DIRECT_OUT_OF_BOUNDS
    );

    // none of that wrote anything
    assert!(memory.iter().all(|b| *b == 0));

    // an empty range at the end is fine
    assert_eq!(get_range(&h, &mut memory, q, id, 3, 0, 0, 0), DIRECT_OK);
}

#[test]
fn ranges_copy_every_row_and_set_range_is_all_or_nothing() {
    let mut h = Harness::new();
    for x in 0..4 {
        h.spawn(&transform_component_at([x as f32, 0.0, 0.0]));
    }
    let q = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 4);
    let size = size_of::<transform::Transform>();
    let id = TRANSFORM_COMPONENT_ID;

    let mut memory = vec![0u8; SCRATCH_LEN];
    assert_eq!(
        get_range(&h, &mut memory, q, id, 1, 3, 100, (3 * size) as i32),
        DIRECT_OK
    );
    let got: Vec<transform::Transform> = memory[100..100 + 3 * size]
        .chunks_exact(size)
        .map(bytemuck::pod_read_unaligned)
        .collect();
    let xs: Vec<f32> = got.iter().map(|t| t.translation[0]).collect();
    assert_eq!(xs, [1.0, 2.0, 3.0]);

    // move every row up by 10
    let moved: Vec<transform::Transform> = (0..4)
        .map(|x| abi_transform([x as f32, 10.0, 0.0]))
        .collect();
    let bytes: &[u8] = bytemuck::cast_slice(&moved);
    memory[200..200 + bytes.len()].copy_from_slice(bytes);
    assert_eq!(
        set_range(&mut h, &memory, q, id, 0, 4, 200, bytes.len() as i32),
        DIRECT_OK
    );
    for row in 0..4 {
        assert_eq!(read(&h, q, row, id), Ok(moved[row as usize]));
    }

    // one bad value in the middle: nothing is written
    let mut bad = moved.clone();
    for t in &mut bad {
        t.translation[1] = 20.0;
    }
    bad[2].scale = [f32::INFINITY; 3];
    let bytes: &[u8] = bytemuck::cast_slice(&bad);
    memory[200..200 + bytes.len()].copy_from_slice(bytes);
    assert_eq!(
        set_range(&mut h, &memory, q, id, 0, 4, 200, bytes.len() as i32),
        DIRECT_BAD_COMPONENT
    );
    for row in 0..4 {
        assert_eq!(read(&h, q, row, id), Ok(moved[row as usize]));
    }
}

#[test]
fn a_row_whose_entity_went_away_is_reported_not_touched() {
    let mut h = Harness::new();
    let (_, kept) = h.spawn(&transform_component());
    let (_, gone) = h.spawn(&transform_component());
    let (_, stripped) = h.spawn(&transform_component());
    let q = register(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 3);

    // host code changes the world mid-stage, which only a flush can do today
    h.world.despawn(gone);
    h.world.entity_mut(stripped).remove::<Transform>();

    let rows: Vec<Entity> = [kept, gone, stripped].into();
    let id = TRANSFORM_COMPONENT_ID;
    for (row, entity) in rows.iter().enumerate() {
        let expected = if *entity == kept {
            DIRECT_OK
        } else {
            DIRECT_ROW_GONE
        };
        let row = row as i32;
        assert_eq!(
            read::<transform::Transform>(&h, q, row, id)
                .err()
                .unwrap_or(DIRECT_OK),
            expected
        );
        assert_eq!(write(&mut h, q, row, id, abi_transform([5.0; 3])), expected);
    }
    // a range over a gone row writes nothing, even to the live one
    let mut memory = vec![0u8; SCRATCH_LEN];
    let size = size_of::<transform::Transform>();
    let values = [abi_transform([6.0; 3]); 2];
    memory[..2 * size].copy_from_slice(bytemuck::cast_slice(&values));
    assert_eq!(
        set_range(&mut h, &memory, q, id, 0, 2, 0, (2 * size) as i32),
        DIRECT_ROW_GONE
    );
    assert_eq!(translation(&h.world, kept), Some([5.0; 3]));
}

#[test]
fn set_stamps_change_ticks_and_get_does_not() {
    let mut h = Harness::new();
    let mut components = transform_component();
    components.extend(component(MESH_COMPONENT_ID, ABI_MESH));
    let (_, entity) = h.spawn(&components);
    let q = register(
        &mut h,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_WRITE, MESH_COMPONENT_ID),
        ],
    );
    assert_eq!(bind(&mut h, q), 1);
    let changed = |h: &Harness| {
        let e = h.world.entity(entity);
        (
            e.get_change_ticks::<Transform>().map(|t| t.changed),
            e.get_change_ticks::<crate::render::ModuleMesh>()
                .map(|t| t.changed),
        )
    };

    let spawned = changed(&h);
    h.world.increment_change_tick();
    assert!(read::<transform::Transform>(&h, q, 0, TRANSFORM_COMPONENT_ID).is_ok());
    assert!(read::<mesh::Mesh>(&h, q, 0, MESH_COMPONENT_ID).is_ok());
    assert_eq!(changed(&h), spawned);

    assert_eq!(
        write(
            &mut h,
            q,
            0,
            TRANSFORM_COMPONENT_ID,
            abi_transform([0.0; 3])
        ),
        DIRECT_OK
    );
    let now = h.world.change_tick();
    assert_eq!(changed(&h), (Some(now), spawned.1));

    h.world.increment_change_tick();
    assert_eq!(write(&mut h, q, 0, MESH_COMPONENT_ID, ABI_MESH), DIRECT_OK);
    let later = h.world.change_tick();
    assert_eq!(changed(&h), (Some(now), Some(later)));
    assert_ne!(now, later);
}

#[test]
fn random_calls_never_panic() {
    let mut seed: u32 = 0x9e37_79b9;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut h = Harness::new();
    for x in 0..5 {
        h.spawn(&transform_component_at([x as f32; 3]));
    }
    h.spawn(&component(MESH_COMPONENT_ID, ABI_MESH));
    let mut memory = vec![0u8; 4096];
    let small = |n: u32| -> i32 {
        match n % 8 {
            0 => i32::MIN,
            1 => -1,
            2 => i32::MAX,
            _ => (n % 64) as i32 - 4,
        }
    };

    for _ in 0..5_000 {
        for b in memory.iter_mut().take(256) {
            *b = next() as u8;
        }
        let a = small(next());
        let b = small(next());
        let c = small(next()) % 8;
        let ptr = (next() % 4200) as i32 - 50;
        let len = small(next()).wrapping_mul((next() % 48) as i32);
        let _ = match next() % 8 {
            0 => direct::code(
                "query_register",
                direct::register(&mut h.state.queries, &memory, ptr % 256, len),
            ),
            1 => bind(&mut h, a % 4),
            2 => row_handle(&h, &mut memory, a % 4, b, ptr),
            3 => get(&h, &mut memory, a % 4, b, c as u32, ptr, len),
            4 => set(&mut h, &memory, a % 4, b, c as u32, ptr, len),
            5 => get_range(&h, &mut memory, a % 4, c as u32, b, a, ptr, len),
            6 => set_range(&mut h, &memory, a % 4, c as u32, b, a, ptr, len),
            _ => {
                h.state.queries.clear_views();
                0
            }
        };
    }
}
