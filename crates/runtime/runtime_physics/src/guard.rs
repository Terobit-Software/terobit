//! keeping a hostile scene from taking the host down. see docs/PHYSICS.md,
//! "Hostile load".
//!
//! - the crowd check (`crowd.rs`) keeps a pile out of rapier before the step
//! - after the step, every contact and sensor pair rapier kept is charged to
//!   the smaller of its two colliders (both when they are the same size), the
//!   rule the crowd check counts by, and a collider charged more than
//!   `MAX_COLLIDER_PAIRS` is crowded: its entity is removed from physics. this
//!   catches what the crowd check's boxes miss (rapier pairs within a small
//!   skin the check doesn't grow boxes by). it isn't a rapier hook: a collider
//!   with hooks turns off rapier's contact recycling, which changed every
//!   honest scene's results and cost a third more per step
//! - so is any body whose pose or velocity came out of the step non-finite or
//!   past `MAX_POSITION`
//!
//! removing an entity from physics takes its body and collider out of
//! rapier at once, so nothing reads them again, and queues the removal of
//! its physics components, so whoever owns it sees it lost physics. a
//! [`PhysicsRemoved`] event names it and why

use std::fmt;

use bevy_ecs::entity::Entity;
use bevy_ecs::event::EntityEvent;
use bevy_ecs::system::Commands;
use rapier3d::prelude::{ActiveEvents, ColliderHandle, ColliderSet};
use runtime_consts::physics::{MAX_COLLIDER_PAIRS, MAX_POSITION};
use tracing::warn;

use crate::components::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity,
};
use crate::contacts::RemovedCollider;
use crate::world::PhysicsWorld;

/// why physics removed an entity's body and collider
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalReason {
    /// its pose or velocity came out of the step not finite
    NotFinite,
    /// its pose came out of the step past `MAX_POSITION`
    OutOfBounds,
    /// its collider overlapped more colliders its size or larger than
    /// `MAX_COLLIDER_PAIRS` in one step
    Crowded {
        /// pairs it was charged for
        pairs: u32,
    },
}

impl fmt::Display for RemovalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "its pose or velocity stopped being finite"),
            Self::OutOfBounds => write!(f, "it went farther than {MAX_POSITION} m from the origin"),
            Self::Crowded { pairs } => write!(
                f,
                "its collider overlapped {pairs} others its size or larger, more than {MAX_COLLIDER_PAIRS}"
            ),
        }
    }
}

/// physics removed `entity`'s body and collider, and is removing its
/// physics components. triggered after the step that found it
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsRemoved {
    /// the entity that lost its physics
    pub entity: Entity,
    /// why physics removed it
    pub reason: RemovalReason,
}

/// the radius of a collider's bounding sphere, 0 if it is gone
fn collider_radius(colliders: &ColliderSet, handle: ColliderHandle) -> f32 {
    colliders.get(handle).map_or(0.0, |collider| {
        collider.shape().compute_local_bounding_sphere().radius
    })
}

/// whether a pose's translation is finite and within `MAX_POSITION`, and its
/// rotation finite
pub fn pose_problem(translation: [f32; 3], rotation: [f32; 4]) -> Option<RemovalReason> {
    if !translation.iter().chain(&rotation).all(|v| v.is_finite()) {
        return Some(RemovalReason::NotFinite);
    }
    if translation.iter().any(|v| v.abs() > MAX_POSITION) {
        return Some(RemovalReason::OutOfBounds);
    }
    None
}

impl PhysicsWorld {
    /// colliders charged more than `MAX_COLLIDER_PAIRS` of the pairs rapier
    /// kept in the last step (each pair charged to its smaller collider,
    /// both when they are the same size), with their charge, in spawn order
    pub(crate) fn crowded(&mut self) -> Vec<(Entity, u32)> {
        let rapier = &self.rapier;
        let slots = rapier
            .colliders
            .iter()
            .map(|(handle, _)| handle.into_raw_parts().0 as usize + 1)
            .max()
            .unwrap_or(0);
        self.charges.clear();
        self.charges.resize(slots, 0);
        let pairs = rapier
            .narrow_phase
            .contact_pairs()
            .map(|pair| (pair.collider1, pair.collider2))
            .chain(
                rapier
                    .narrow_phase
                    .intersection_pairs()
                    .map(|(a, b, _)| (a, b)),
            );
        for (a, b) in pairs {
            let (ra, rb) = (
                collider_radius(&rapier.colliders, a),
                collider_radius(&rapier.colliders, b),
            );
            for (handle, pays) in [(a, ra <= rb), (b, rb <= ra)] {
                if pays
                    && let Some(charge) = self.charges.get_mut(handle.into_raw_parts().0 as usize)
                {
                    *charge += 1;
                }
            }
        }
        let mut crowded = Vec::new();
        for (handle, collider) in rapier.colliders.iter() {
            let charged = self
                .charges
                .get(handle.into_raw_parts().0 as usize)
                .copied()
                .unwrap_or(0);
            if charged > MAX_COLLIDER_PAIRS
                && let Some(entity) = Self::entity_of(collider.user_data)
            {
                crowded.push((entity, charged));
            }
        }
        crowded.sort_unstable_by_key(|(entity, _)| crate::contacts::spawn_order(*entity));
        crowded
    }

    /// takes `entity`'s body and collider out of rapier now, the way the
    /// removal observers would, so nothing reads them before its components
    /// go. a collider that was touching something gives a removed stop next
    /// step. false if physics had neither
    pub(crate) fn take_out(&mut self, entity: Entity) -> bool {
        let mut had = false;
        if let Some(handle) = self.colliders.remove(&entity) {
            had = true;
            if let Some(removed) = self.rapier.remove_collider(handle) {
                let reports = removed
                    .active_events()
                    .contains(ActiveEvents::COLLISION_EVENTS);
                self.removed_colliders
                    .insert(handle, RemovedCollider { entity, reports });
            }
        }
        if let Some(entry) = self.bodies.remove(&entity) {
            had = true;
            self.rapier.remove_body_with_colliders(entry.handle, false);
        }
        self.crowd.dirty |= had;
        had
    }
}

/// takes `entity` out of physics for `reason`: out of rapier now, its
/// physics components removed when `commands` apply, and a warning and a
/// [`PhysicsRemoved`] for whoever owns it
pub fn remove_from_physics(
    world: &mut PhysicsWorld,
    commands: &mut Commands,
    entity: Entity,
    reason: RemovalReason,
) {
    if !world.take_out(entity) {
        return;
    }
    warn!("Physics removed the body and collider of {entity}: {reason}");
    world.removals = world.removals.saturating_add(1);
    if let Ok(mut entity_commands) = commands.get_entity(entity) {
        entity_commands.try_remove::<(
            PhysicsBody,
            PhysicsCollider,
            PhysicsVelocity,
            PhysicsExternalForce,
            PhysicsExternalImpulse,
        )>();
    }
    commands.trigger(PhysicsRemoved { entity, reason });
}
