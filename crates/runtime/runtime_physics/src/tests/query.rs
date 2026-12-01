//! raycasts, shape casts and overlaps: hits, misses, filters, order, the cap
//! and refused requests

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{Entity, World};
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use runtime_consts::physics::{MAX_QUERY_HITS, MAX_RAY_LENGTH, MIN_SHAPE_SIZE};

use crate::{
    ColliderShape, CollisionGroups, OverlapRequest, PhysicsBody, PhysicsCollider, PhysicsPlugin,
    PhysicsSettings, PhysicsValueError, PhysicsWorld, QueryFilterSpec, QueryRequestError,
    QueryShape, RayRequest, ShapeCastRequest,
};

/// physics without gravity, so nothing moves between a spawn and a query
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    app.update();
    app
}

fn tick(app: &mut App) {
    app.world_mut().run_schedule(FixedUpdate);
}

fn physics(app: &App) -> &PhysicsWorld {
    app.world().resource::<PhysicsWorld>()
}

/// a fixed 1 m cube collider centered at `at`
fn block(world: &mut World, at: [f32; 3]) -> Entity {
    world
        .spawn((
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::from_xyz(at[0], at[1], at[2]),
        ))
        .id()
}

const DOWN: [f32; 3] = [0.0, -1.0, 0.0];

fn ray(origin: [f32; 3], direction: [f32; 3], max: f32) -> RayRequest {
    RayRequest::new(origin, direction, max, true, QueryFilterSpec::default()).unwrap()
}

fn ray_with(filter: QueryFilterSpec) -> RayRequest {
    RayRequest::new([0.0, 10.0, 0.0], DOWN, 100.0, true, filter).unwrap()
}

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}

#[test]
fn a_ray_hits_the_nearest_collider_with_point_normal_and_distance() {
    let mut app = app();
    let low = block(app.world_mut(), [0.0, 0.0, 0.0]);
    let high = block(app.world_mut(), [0.0, 3.0, 0.0]);
    tick(&mut app);
    let hit = physics(&app)
        .raycast(&ray([0.0, 10.0, 0.0], DOWN, 100.0))
        .unwrap();
    assert_eq!(hit.entity, high);
    assert!(close(hit.point, [0.0, 3.5, 0.0]), "{:?}", hit.point);
    assert!(close(hit.normal, [0.0, 1.0, 0.0]), "{:?}", hit.normal);
    assert!((hit.distance - 6.5).abs() < 1e-4);

    // the direction is normalized
    let long = ray([0.0, 10.0, 0.0], [0.0, -7.0, 0.0], 100.0);
    assert_eq!(long.direction(), DOWN);
    assert_eq!(physics(&app).raycast(&long).map(|h| h.entity), Some(high));

    // all of them, nearest first
    let all = physics(&app).raycast_all(&ray([0.0, 10.0, 0.0], DOWN, 100.0));
    assert_eq!(
        all.iter().map(|h| h.entity).collect::<Vec<_>>(),
        [high, low]
    );
    assert!((all[1].distance - 9.5).abs() < 1e-4);
}

#[test]
fn misses_and_the_max_distance() {
    let mut app = app();
    block(app.world_mut(), [0.0, 0.0, 0.0]);
    tick(&mut app);
    let world = physics(&app);
    // pointing away, off to the side, and stopping short
    assert_eq!(
        world.raycast(&ray([0.0, 10.0, 0.0], [0.0, 1.0, 0.0], 100.0)),
        None
    );
    assert_eq!(world.raycast(&ray([5.0, 10.0, 0.0], DOWN, 100.0)), None);
    assert_eq!(world.raycast(&ray([0.0, 10.0, 0.0], DOWN, 9.4)), None);
    assert!(world.raycast(&ray([0.0, 10.0, 0.0], DOWN, 9.51)).is_some());
    assert_eq!(
        world.raycast_all(&ray([0.0, 10.0, 0.0], DOWN, 9.4)),
        [] as [crate::query::QueryHit; 0]
    );
}

#[test]
fn solid_and_hollow_rays_starting_inside() {
    let mut app = app();
    let inside = block(app.world_mut(), [0.0, 0.0, 0.0]);
    tick(&mut app);
    let solid = physics(&app).raycast(&ray([0.0; 3], DOWN, 10.0)).unwrap();
    assert_eq!((solid.entity, solid.distance), (inside, 0.0));
    let hollow = RayRequest::new([0.0; 3], DOWN, 10.0, false, QueryFilterSpec::default()).unwrap();
    let hit = physics(&app).raycast(&hollow).unwrap();
    assert_eq!(hit.entity, inside);
    assert!((hit.distance - 0.5).abs() < 1e-4, "{}", hit.distance);
}

#[test]
fn groups_sensors_and_exclude_filter_hits() {
    let mut app = app();
    let plain = block(app.world_mut(), [0.0, 0.0, 0.0]);
    let grouped = app
        .world_mut()
        .spawn((
            PhysicsCollider::cuboid(0.5, 0.5, 0.5)
                .unwrap()
                .with_groups(CollisionGroups {
                    memberships: 0b10,
                    filter: u32::MAX,
                }),
            Transform::from_xyz(0.0, 2.0, 0.0),
        ))
        .id();
    let sensor = app
        .world_mut()
        .spawn((
            PhysicsCollider::cuboid(0.5, 0.5, 0.5)
                .unwrap()
                .with_sensor(true),
            Transform::from_xyz(0.0, 4.0, 0.0),
        ))
        .id();
    tick(&mut app);
    let world = physics(&app);
    let first = |filter| world.raycast(&ray_with(filter)).map(|h| h.entity);

    assert_eq!(first(QueryFilterSpec::default()), Some(sensor));
    let no_sensors = QueryFilterSpec {
        sensors: false,
        ..Default::default()
    };
    assert_eq!(first(no_sensors), Some(grouped));
    // only colliders in group 2: the sensor is in every group, so it would
    // match too
    let group_two = QueryFilterSpec {
        groups: CollisionGroups {
            memberships: u32::MAX,
            filter: 0b10,
        },
        sensors: false,
        ..Default::default()
    };
    assert_eq!(first(group_two), Some(grouped));
    // the plain block is in every group too, so excluding the grouped one
    // leaves it
    let group_two = QueryFilterSpec {
        exclude: Some(grouped),
        ..group_two
    };
    assert_eq!(first(group_two), Some(plain));
    let group_two = QueryFilterSpec {
        groups: CollisionGroups {
            memberships: u32::MAX,
            filter: 0b10,
        },
        sensors: false,
        ..Default::default()
    };
    assert_eq!(first(group_two), Some(grouped));
    // a query in no group hits nothing
    let nothing = QueryFilterSpec {
        groups: CollisionGroups {
            memberships: 0,
            filter: u32::MAX,
        },
        ..Default::default()
    };
    assert_eq!(first(nothing), None);
    let shooter = QueryFilterSpec {
        sensors: false,
        exclude: Some(grouped),
        ..Default::default()
    };
    assert_eq!(first(shooter), Some(plain));
}

#[test]
fn ties_are_ordered_by_spawn_order_and_the_cap_holds() {
    let mut app = app();
    // a flat sheet of cubes all touching the query box, spawned in a
    // known order
    let side = 20;
    let mut spawned = Vec::new();
    for i in 0..side * side {
        let (x, z) = ((i % side) as f32 * 1.1, (i / side) as f32 * 1.1);
        spawned.push(block(app.world_mut(), [x, 0.0, z]));
    }
    assert!(spawned.len() > MAX_QUERY_HITS as usize);
    tick(&mut app);
    let all = QueryShape::new(
        ColliderShape::Cuboid {
            half_extents: [100.0, 1.0, 100.0],
        },
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap();
    let hits = physics(&app).overlap(&OverlapRequest::new(all, QueryFilterSpec::default()));
    assert_eq!(hits.len(), MAX_QUERY_HITS as usize);
    // every distance is 0, so the first spawned come first
    let entities: Vec<_> = hits.iter().map(|h| h.entity).collect();
    assert_eq!(entities, spawned[..MAX_QUERY_HITS as usize]);

    // a ray along the row: nearest first, and capped too
    let along = ray([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1_000.0);
    let hits = physics(&app).raycast_all(&along);
    assert_eq!(hits.len(), side);
    assert!(hits.windows(2).all(|w| w[0].distance <= w[1].distance));
    assert_eq!(hits[0].entity, spawned[0]);
}

#[test]
fn a_shape_cast_finds_the_first_thing_in_its_way() {
    let mut app = app();
    block(app.world_mut(), [0.0, 0.0, 0.0]);
    let top = block(app.world_mut(), [0.0, 5.0, 0.0]);
    tick(&mut app);
    let ball = QueryShape::new(
        ColliderShape::Sphere { radius: 0.5 },
        [0.0, 10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap();
    let cast = ShapeCastRequest::new(ball, DOWN, 100.0, QueryFilterSpec::default()).unwrap();
    let hit = physics(&app).shapecast(&cast).unwrap();
    assert_eq!(hit.entity, top);
    // the ball's bottom reaches the top face at 5.5 after 4 m
    assert!((hit.distance - 4.0).abs() < 1e-3, "{}", hit.distance);
    // the contact solver's witness is within a few mm
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-2);
    assert!(near(hit.point, [0.0, 5.5, 0.0]), "{:?}", hit.point);
    assert!(near(hit.normal, [0.0, 1.0, 0.0]), "{:?}", hit.normal);

    let short = ShapeCastRequest::new(ball, DOWN, 3.9, QueryFilterSpec::default()).unwrap();
    assert_eq!(physics(&app).shapecast(&short), None);
    let away =
        ShapeCastRequest::new(ball, [1.0, 0.0, 0.0], 100.0, QueryFilterSpec::default()).unwrap();
    assert_eq!(physics(&app).shapecast(&away), None);
}

#[test]
fn an_overlap_finds_everything_touching_a_turned_shape() {
    let mut app = app();
    let a = block(app.world_mut(), [0.0, 0.0, 0.0]);
    let b = block(app.world_mut(), [3.0, 0.0, 0.0]);
    let _far = block(app.world_mut(), [0.0, 0.0, 3.0]);
    tick(&mut app);
    // a long thin box along X; turned 90° about Y it lies along Z instead
    let bar = ColliderShape::Cuboid {
        half_extents: [2.0, 0.1, 0.1],
    };
    let along_x = QueryShape::new(bar, [1.5, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]).unwrap();
    let hits = physics(&app).overlap(&OverlapRequest::new(along_x, QueryFilterSpec::default()));
    assert_eq!(hits.iter().map(|h| h.entity).collect::<Vec<_>>(), [a, b]);
    assert!(close(hits[1].point, [3.0, 0.0, 0.0]));
    assert_eq!((hits[0].normal, hits[0].distance), ([0.0; 3], 0.0));
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let along_z = QueryShape::new(bar, [1.5, 0.0, 0.0], [0.0, half, 0.0, half]).unwrap();
    let hits = physics(&app).overlap(&OverlapRequest::new(along_z, QueryFilterSpec::default()));
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn a_query_sees_the_last_tick_not_changes_since() {
    let mut app = app();
    tick(&mut app);
    let new = block(app.world_mut(), [0.0, 0.0, 0.0]);
    let down = ray([0.0, 10.0, 0.0], DOWN, 100.0);
    // not stepped yet
    assert_eq!(physics(&app).raycast(&down), None);
    tick(&mut app);
    assert_eq!(physics(&app).raycast(&down).map(|h| h.entity), Some(new));
    // moved, but not stepped: still where it was
    app.world_mut()
        .get_mut::<Transform>(new)
        .unwrap()
        .translation
        .x = 50.0;
    assert_eq!(physics(&app).raycast(&down).map(|h| h.entity), Some(new));
    tick(&mut app);
    assert_eq!(physics(&app).raycast(&down), None);
    // removal is seen at once
    let back = block(app.world_mut(), [0.0, 0.0, 0.0]);
    tick(&mut app);
    app.world_mut().entity_mut(back).despawn();
    assert_eq!(physics(&app).raycast(&down), None);
    // a body's collider is hit as the body
    let body = app
        .world_mut()
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::sphere(1.0).unwrap(),
            Transform::from_xyz(0.0, 0.0, 0.0),
        ))
        .id();
    tick(&mut app);
    assert_eq!(physics(&app).raycast(&down).map(|h| h.entity), Some(body));
}

#[test]
fn bad_requests_are_refused() {
    let filter = QueryFilterSpec::default();
    let ok = [0.0, 0.0, 0.0];
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            RayRequest::new([bad, 0.0, 0.0], DOWN, 1.0, true, filter),
            Err(QueryRequestError::NotFinite { field: "origin" })
        );
        assert_eq!(
            RayRequest::new(ok, [0.0, bad, 0.0], 1.0, true, filter),
            Err(QueryRequestError::NotFinite { field: "direction" })
        );
        assert!(matches!(
            RayRequest::new(ok, DOWN, bad, true, filter),
            Err(QueryRequestError::BadDistance { .. })
        ));
        assert!(
            QueryShape::new(
                ColliderShape::Sphere { radius: 1.0 },
                [bad; 3],
                [0.0, 0.0, 0.0, 1.0]
            )
            .is_err()
        );
        assert!(
            QueryShape::new(
                ColliderShape::Sphere { radius: 1.0 },
                ok,
                [bad, 0.0, 0.0, 1.0]
            )
            .is_err()
        );
    }
    for zero in [[0.0; 3], [1e-9, 0.0, 0.0]] {
        assert_eq!(
            RayRequest::new(ok, zero, 1.0, true, filter),
            Err(QueryRequestError::ZeroDirection)
        );
    }
    for far in [-0.1, MAX_RAY_LENGTH.next_up(), f32::MAX] {
        assert!(matches!(
            RayRequest::new(ok, DOWN, far, true, filter),
            Err(QueryRequestError::BadDistance { .. })
        ));
    }
    assert!(RayRequest::new(ok, DOWN, MAX_RAY_LENGTH, true, filter).is_ok());
    assert!(RayRequest::new(ok, DOWN, 0.0, true, filter).is_ok());
    assert_eq!(
        QueryShape::new(ColliderShape::Sphere { radius: 1.0 }, ok, [0.0; 4]),
        Err(QueryRequestError::BadRotation)
    );
    // shape sizes go through the collider constructors
    let small = QueryShape::new(
        ColliderShape::Cuboid {
            half_extents: [1.0, MIN_SHAPE_SIZE.next_down(), 1.0],
        },
        ok,
        [0.0, 0.0, 0.0, 1.0],
    );
    assert!(matches!(
        small,
        Err(QueryRequestError::BadShape {
            source: PhysicsValueError::OutOfRange {
                field: "half_extents.y",
                ..
            }
        })
    ));
    let ball = QueryShape::new(
        ColliderShape::Sphere { radius: 1.0 },
        ok,
        [0.0, 0.0, 0.0, 2.0],
    )
    .unwrap();
    assert!(ShapeCastRequest::new(ball, [0.0; 3], 1.0, filter).is_err());
    assert!(ShapeCastRequest::new(ball, DOWN, MAX_RAY_LENGTH * 2.0, filter).is_err());
}
