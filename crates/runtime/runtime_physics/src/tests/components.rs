//! the constructors refuse every value rapier mustn't see

use runtime_consts::physics::{
    DEFAULT_DENSITY, DEFAULT_FRICTION, MAX_DAMPING, MAX_DENSITY, MAX_FRICTION, MAX_GRAVITY_SCALE,
    MAX_RESTITUTION, MAX_SHAPE_SIZE, MIN_DENSITY, MIN_SHAPE_SIZE,
};

use crate::{
    BodyKind, ColliderShape, CollisionGroups, LockedAxes, PhysicsBody, PhysicsCollider,
    PhysicsValueError,
};

const NOT_FINITE: [f32; 4] = [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

/// one past `value` toward +infinity
fn above(value: f32) -> f32 {
    value.next_up()
}

/// one past `value` toward -infinity
fn below(value: f32) -> f32 {
    value.next_down()
}

fn is_not_finite(result: Result<impl std::fmt::Debug, PhysicsValueError>, field: &str) {
    match result {
        Err(PhysicsValueError::NotFinite { field: got, .. }) => assert_eq!(got, field),
        other => panic!("expected {field} to be refused as not finite, got {other:?}"),
    }
}

fn is_out_of_range(result: Result<impl std::fmt::Debug, PhysicsValueError>, field: &str) {
    match result {
        Err(PhysicsValueError::OutOfRange { field: got, .. }) => assert_eq!(got, field),
        other => panic!("expected {field} to be refused as out of range, got {other:?}"),
    }
}

#[test]
fn body_defaults() {
    for (body, kind) in [
        (PhysicsBody::dynamic(), BodyKind::Dynamic),
        (PhysicsBody::fixed(), BodyKind::Fixed),
        (
            PhysicsBody::kinematic_position(),
            BodyKind::KinematicPosition,
        ),
        (
            PhysicsBody::kinematic_velocity(),
            BodyKind::KinematicVelocity,
        ),
    ] {
        assert_eq!(body, PhysicsBody::new(kind));
        assert_eq!(body.kind(), kind);
        assert_eq!(body.gravity_scale(), 1.0);
        assert_eq!(body.linear_damping(), 0.0);
        assert_eq!(body.angular_damping(), 0.0);
        assert_eq!(body.locked_axes(), LockedAxes::default());
        assert!(!body.ccd());
        assert!(body.can_sleep());
    }
}

#[test]
fn physics_owns_the_transform_of_bodies_it_moves() {
    assert!(BodyKind::Dynamic.physics_owns_transform());
    assert!(BodyKind::KinematicVelocity.physics_owns_transform());
    assert!(!BodyKind::Fixed.physics_owns_transform());
    assert!(!BodyKind::KinematicPosition.physics_owns_transform());
}

#[test]
fn body_setters_keep_valid_values() {
    let locks = LockedAxes {
        translation: [true, false, true],
        rotation: [false, true, false],
    };
    let body = PhysicsBody::dynamic()
        .with_gravity_scale(-MAX_GRAVITY_SCALE)
        .unwrap()
        .with_damping(0.5, MAX_DAMPING)
        .unwrap()
        .with_locked_axes(locks)
        .with_ccd(true)
        .with_can_sleep(false);
    assert_eq!(body.gravity_scale(), -MAX_GRAVITY_SCALE);
    assert_eq!(body.linear_damping(), 0.5);
    assert_eq!(body.angular_damping(), MAX_DAMPING);
    assert_eq!(body.locked_axes(), locks);
    assert!(body.ccd());
    assert!(!body.can_sleep());
    // zero gravity scale floats
    assert_eq!(
        PhysicsBody::dynamic()
            .with_gravity_scale(0.0)
            .unwrap()
            .gravity_scale(),
        0.0
    );
}

#[test]
fn body_values_out_of_range_are_refused() {
    let body = PhysicsBody::dynamic();
    for bad in NOT_FINITE {
        is_not_finite(body.with_gravity_scale(bad), "gravity_scale");
        is_not_finite(body.with_damping(bad, 0.0), "linear_damping");
        is_not_finite(body.with_damping(0.0, bad), "angular_damping");
    }
    for bad in [
        above(MAX_GRAVITY_SCALE),
        below(-MAX_GRAVITY_SCALE),
        f32::MAX,
    ] {
        is_out_of_range(body.with_gravity_scale(bad), "gravity_scale");
    }
    for bad in [below(0.0), -1.0, above(MAX_DAMPING), f32::MAX] {
        is_out_of_range(body.with_damping(bad, 0.0), "linear_damping");
        is_out_of_range(body.with_damping(0.0, bad), "angular_damping");
    }
}

#[test]
fn collider_defaults() {
    let collider = PhysicsCollider::sphere(1.0).unwrap();
    assert_eq!(collider.shape(), ColliderShape::Sphere { radius: 1.0 });
    assert_eq!(collider.density(), DEFAULT_DENSITY);
    assert_eq!(collider.friction(), DEFAULT_FRICTION);
    assert_eq!(collider.restitution(), 0.0);
    assert!(!collider.sensor());
    assert_eq!(collider.groups(), CollisionGroups::default());
    assert_eq!(collider.groups().memberships, u32::MAX);
    assert_eq!(collider.groups().filter, u32::MAX);
}

#[test]
fn every_shape_takes_sizes_at_both_bounds() {
    for size in [MIN_SHAPE_SIZE, 1.0, MAX_SHAPE_SIZE] {
        assert_eq!(
            PhysicsCollider::cuboid(size, size, size).unwrap().shape(),
            ColliderShape::Cuboid {
                half_extents: [size; 3]
            }
        );
        assert_eq!(
            PhysicsCollider::sphere(size).unwrap().shape(),
            ColliderShape::Sphere { radius: size }
        );
        assert_eq!(
            PhysicsCollider::capsule(size, size).unwrap().shape(),
            ColliderShape::Capsule {
                half_height: size,
                radius: size
            }
        );
        assert_eq!(
            PhysicsCollider::cylinder(size, size).unwrap().shape(),
            ColliderShape::Cylinder {
                half_height: size,
                radius: size
            }
        );
    }
}

#[test]
fn bad_shape_sizes_are_refused() {
    for bad in NOT_FINITE {
        is_not_finite(PhysicsCollider::cuboid(bad, 1.0, 1.0), "half_extents.x");
        is_not_finite(PhysicsCollider::cuboid(1.0, bad, 1.0), "half_extents.y");
        is_not_finite(PhysicsCollider::cuboid(1.0, 1.0, bad), "half_extents.z");
        is_not_finite(PhysicsCollider::sphere(bad), "radius");
        is_not_finite(PhysicsCollider::capsule(bad, 1.0), "half_height");
        is_not_finite(PhysicsCollider::capsule(1.0, bad), "radius");
        is_not_finite(PhysicsCollider::cylinder(bad, 1.0), "half_height");
        is_not_finite(PhysicsCollider::cylinder(1.0, bad), "radius");
    }
    for bad in [
        0.0,
        -0.0,
        -1.0,
        f32::MIN_POSITIVE,
        below(MIN_SHAPE_SIZE),
        above(MAX_SHAPE_SIZE),
        f32::MAX,
    ] {
        is_out_of_range(PhysicsCollider::cuboid(bad, 1.0, 1.0), "half_extents.x");
        is_out_of_range(PhysicsCollider::cuboid(1.0, bad, 1.0), "half_extents.y");
        is_out_of_range(PhysicsCollider::cuboid(1.0, 1.0, bad), "half_extents.z");
        is_out_of_range(PhysicsCollider::sphere(bad), "radius");
        is_out_of_range(PhysicsCollider::capsule(bad, 1.0), "half_height");
        is_out_of_range(PhysicsCollider::capsule(1.0, bad), "radius");
        is_out_of_range(PhysicsCollider::cylinder(bad, 1.0), "half_height");
        is_out_of_range(PhysicsCollider::cylinder(1.0, bad), "radius");
    }
}

#[test]
fn collider_material_bounds_are_inclusive() {
    let collider = PhysicsCollider::sphere(1.0).unwrap();
    for ok in [MIN_DENSITY, 1_000.0, MAX_DENSITY] {
        assert_eq!(collider.with_density(ok).unwrap().density(), ok);
    }
    for ok in [0.0, 1.0, MAX_FRICTION] {
        assert_eq!(collider.with_friction(ok).unwrap().friction(), ok);
    }
    for ok in [0.0, 0.5, MAX_RESTITUTION] {
        assert_eq!(collider.with_restitution(ok).unwrap().restitution(), ok);
    }
    let groups = CollisionGroups {
        memberships: 0b01,
        filter: 0,
    };
    let collider = collider.with_sensor(true).with_groups(groups);
    assert!(collider.sensor());
    assert_eq!(collider.groups(), groups);
}

#[test]
fn bad_collider_materials_are_refused() {
    let collider = PhysicsCollider::sphere(1.0).unwrap();
    for bad in NOT_FINITE {
        is_not_finite(collider.with_density(bad), "density");
        is_not_finite(collider.with_friction(bad), "friction");
        is_not_finite(collider.with_restitution(bad), "restitution");
    }
    // zero density would give a body no mass
    for bad in [0.0, -0.0, -1.0, below(MIN_DENSITY), above(MAX_DENSITY)] {
        is_out_of_range(collider.with_density(bad), "density");
    }
    for bad in [below(0.0), -1.0, above(MAX_FRICTION)] {
        is_out_of_range(collider.with_friction(bad), "friction");
    }
    // more than 1 would add energy on every bounce
    for bad in [below(0.0), above(MAX_RESTITUTION), 2.0] {
        is_out_of_range(collider.with_restitution(bad), "restitution");
    }
}

#[test]
fn errors_name_the_field_and_the_range() {
    let message = PhysicsCollider::sphere(0.0).unwrap_err().to_string();
    assert!(message.contains("`radius`"), "{message}");
    assert!(message.contains(&MIN_SHAPE_SIZE.to_string()), "{message}");
    assert!(message.contains(&MAX_SHAPE_SIZE.to_string()), "{message}");
    let message = PhysicsBody::dynamic()
        .with_gravity_scale(f32::NAN)
        .unwrap_err()
        .to_string();
    assert!(message.contains("`gravity_scale`"), "{message}");
    assert!(message.contains("finite"), "{message}");
}

#[test]
fn motion_components_take_vectors_up_to_their_limits() {
    use runtime_consts::physics::{MAX_ANGULAR_SPEED, MAX_FORCE, MAX_IMPULSE, MAX_LINEAR_SPEED};

    use crate::{PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity};

    let v =
        PhysicsVelocity::new([MAX_LINEAR_SPEED, 0.0, 0.0], [0.0, 0.0, -MAX_ANGULAR_SPEED]).unwrap();
    assert_eq!(v.linear(), [MAX_LINEAR_SPEED, 0.0, 0.0]);
    assert_eq!(v.angular(), [0.0, 0.0, -MAX_ANGULAR_SPEED]);
    assert_eq!(PhysicsVelocity::default(), PhysicsVelocity::ZERO);
    let f = PhysicsExternalForce::new([0.0, MAX_FORCE, 0.0], [MAX_FORCE, 0.0, 0.0]).unwrap();
    assert_eq!(f.force(), [0.0, MAX_FORCE, 0.0]);
    assert_eq!(f.torque(), [MAX_FORCE, 0.0, 0.0]);
    let i = PhysicsExternalImpulse::new([MAX_IMPULSE, 0.0, 0.0], [0.0; 3]).unwrap();
    assert_eq!(i.linear(), [MAX_IMPULSE, 0.0, 0.0]);
    assert!(!i.is_zero());
    assert!(PhysicsExternalImpulse::default().is_zero());
}

#[test]
fn motion_components_refuse_bad_vectors() {
    use runtime_consts::physics::{MAX_ANGULAR_SPEED, MAX_FORCE, MAX_IMPULSE, MAX_LINEAR_SPEED};

    use crate::{PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity};

    fn is_too_long(result: Result<impl std::fmt::Debug, PhysicsValueError>, field: &str) {
        match result {
            Err(PhysicsValueError::TooLong { field: got, .. }) => assert_eq!(got, field),
            other => panic!("expected {field} to be refused as too long, got {other:?}"),
        }
    }
    let zero = [0.0; 3];
    for bad in NOT_FINITE {
        for v in [[bad, 0.0, 0.0], [0.0, bad, 0.0], [0.0, 0.0, bad]] {
            is_not_finite(PhysicsVelocity::new(v, zero), "linear velocity");
            is_not_finite(PhysicsVelocity::new(zero, v), "angular velocity");
            is_not_finite(PhysicsExternalForce::new(v, zero), "force");
            is_not_finite(PhysicsExternalForce::new(zero, v), "torque");
            is_not_finite(PhysicsExternalImpulse::new(v, zero), "linear impulse");
            is_not_finite(PhysicsExternalImpulse::new(zero, v), "angular impulse");
        }
    }
    // the length is checked, not each part: each part here is under the max
    let diagonal = |max: f32| [max * 0.6, max * 0.6, max * 0.6];
    is_too_long(
        PhysicsVelocity::new(diagonal(MAX_LINEAR_SPEED), zero),
        "linear velocity",
    );
    is_too_long(
        PhysicsVelocity::new(zero, diagonal(MAX_ANGULAR_SPEED)),
        "angular velocity",
    );
    is_too_long(
        PhysicsExternalForce::new(diagonal(MAX_FORCE), zero),
        "force",
    );
    is_too_long(
        PhysicsExternalForce::new(zero, diagonal(MAX_FORCE)),
        "torque",
    );
    is_too_long(
        PhysicsExternalImpulse::new(diagonal(MAX_IMPULSE), zero),
        "linear impulse",
    );
    is_too_long(
        PhysicsExternalImpulse::new(zero, diagonal(MAX_IMPULSE)),
        "angular impulse",
    );
    // just over, and so large the length overflows to infinity
    is_too_long(
        PhysicsVelocity::new([above(MAX_LINEAR_SPEED), 0.0, 0.0], zero),
        "linear velocity",
    );
    is_too_long(
        PhysicsVelocity::new([f32::MAX, f32::MAX, 0.0], zero),
        "linear velocity",
    );
}
