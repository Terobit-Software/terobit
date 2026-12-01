//! checks for tests, here and in crates that drive physics through their own
//! components (the sandbox). only built for tests and with the
//! `test-support` feature

use bevy_ecs::prelude::{With, World};

use crate::{PhysicsBody, PhysicsCollider, PhysicsWorld};

/// panics unless every map entry names a live entity with the component and
/// a live rapier object whose user data names it back, and rapier and the
/// world hold nothing else
pub fn assert_consistent(world: &mut World) {
    let bodies = world
        .query_filtered::<(), With<PhysicsBody>>()
        .iter(world)
        .count();
    let colliders = world
        .query_filtered::<(), With<PhysicsCollider>>()
        .iter(world)
        .count();
    let physics = world.resource::<PhysicsWorld>();
    let rapier = physics.rapier();
    assert_eq!(rapier.bodies.len(), physics.body_count(), "rapier bodies");
    assert_eq!(
        rapier.colliders.len(),
        physics.collider_count(),
        "rapier colliders"
    );
    for (entity, entry) in &physics.bodies {
        assert!(
            world.get::<PhysicsBody>(*entity).is_some(),
            "{entity} lost its body"
        );
        let body = rapier
            .bodies
            .get(entry.handle)
            .unwrap_or_else(|| panic!("{entity}'s rapier body is gone"));
        assert_eq!(PhysicsWorld::entity_of(body.user_data), Some(*entity));
    }
    for (entity, handle) in &physics.colliders {
        assert!(
            world.get::<PhysicsCollider>(*entity).is_some(),
            "{entity} lost its collider"
        );
        let collider = rapier
            .colliders
            .get(*handle)
            .unwrap_or_else(|| panic!("{entity}'s rapier collider is gone"));
        assert_eq!(PhysicsWorld::entity_of(collider.user_data), Some(*entity));
        // a collider is on its own entity's body, or on none
        assert_eq!(
            collider.parent(),
            physics.body_handle(*entity),
            "{entity}'s collider parent"
        );
    }
    assert_eq!(physics.body_count(), bodies, "bodies in the world");
    assert_eq!(
        physics.collider_count(),
        colliders,
        "colliders in the world"
    );
}
