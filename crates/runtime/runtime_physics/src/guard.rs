//! keeping a hostile scene from taking the host down. see docs/PHYSICS.md,
//! "Hostile load".
//!
//! - [`PairBudget`] is the rapier hook every collider turns on. it charges
//!   each contact or sensor pair to the smaller of its two colliders (both
//!   when they are the same size) and refuses a pair once a collider has
//!   been charged `MAX_COLLIDER_PAIRS` this step, so rapier computes no
//!   contacts for it. a pile of overlapping bodies would otherwise cost a
//!   contact manifold for every two of them
//! - after the step, a collider charged past the budget is crowded, and its
//!   entity is removed from physics, as is any body whose pose or velocity
//!   came out of the step non-finite or past `MAX_POSITION`
//!
//! removing an entity from physics takes its body and collider out of
//! rapier at once, so nothing reads them again, and queues the removal of
//! its physics components, so whoever owns it sees it lost physics. a
//! [`PhysicsRemoved`] event names it and why

use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

use bevy_ecs::entity::Entity;
use bevy_ecs::event::EntityEvent;
use bevy_ecs::system::Commands;
use rapier3d::prelude::{
    ActiveEvents, ColliderHandle, ColliderSet, PairFilterContext, PhysicsHooks, SolverFlags,
};
use runtime_consts::physics::{MAX_COLLIDER_PAIRS, MAX_POSITION};
use tracing::warn;

use crate::components::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity,
};
use crate::contacts::RemovedCollider;
use crate::world::PhysicsWorld;

/// why physics removed an entity's body and collider
#[derive(Debug, Clone, Copy, PartialEq)]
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
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq)]
pub struct PhysicsRemoved {
    pub entity: Entity,
    pub reason: RemovalReason,
}

/// how many pairs each collider was charged for this step, by collider slot.
/// atomics only because rapier's hooks take `&self` and must be `Sync`; the
/// narrow phase calls them in order on one thread, so which pairs are
/// refused is the same on every run
pub(crate) struct PairBudget<'a> {
    charges: &'a [AtomicU32],
}

impl<'a> PairBudget<'a> {
    pub fn new(charges: &'a [AtomicU32]) -> Self {
        Self { charges }
    }

    /// charges `handle` one pair. false once it is past the budget, and
    /// for a slot past the table, which can't happen: the table covers
    /// every slot the sync gave out
    fn charge(&self, handle: ColliderHandle) -> bool {
        let slot = handle.into_raw_parts().0 as usize;
        match self.charges.get(slot) {
            Some(charge) => charge.fetch_add(1, Ordering::Relaxed) < MAX_COLLIDER_PAIRS,
            None => false,
        }
    }

    /// whether the pair may touch this step, charging it
    fn allow(&self, context: &PairFilterContext) -> bool {
        let radius = |handle| collider_radius(context.colliders, handle);
        let (r1, r2) = (radius(context.collider1), radius(context.collider2));
        // the smaller one pays; both when they are the same size. `&`, not
        // `&&`: both are charged even when the first is past the budget
        let first = r1 > r2 || self.charge(context.collider1);
        let second = r2 > r1 || self.charge(context.collider2);
        first & second
    }
}

/// the radius of a collider's bounding sphere, 0 if it is gone
fn collider_radius(colliders: &ColliderSet, handle: ColliderHandle) -> f32 {
    colliders
        .get(handle)
        .map(|collider| collider.shape().compute_local_bounding_sphere().radius)
        .unwrap_or(0.0)
}

impl PhysicsHooks for PairBudget<'_> {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        // what rapier uses without hooks, so a pair within budget is
        // solved exactly as before
        self.allow(context).then(SolverFlags::default)
    }

    fn filter_intersection_pair(&self, context: &PairFilterContext) -> bool {
        self.allow(context)
    }
}

/// whether a pose's translation is finite and within `MAX_POSITION`, and its
/// rotation finite
pub(crate) fn pose_problem(translation: [f32; 3], rotation: [f32; 4]) -> Option<RemovalReason> {
    if !translation.iter().chain(&rotation).all(|v| v.is_finite()) {
        return Some(RemovalReason::NotFinite);
    }
    if translation.iter().any(|v| v.abs() > MAX_POSITION) {
        return Some(RemovalReason::OutOfBounds);
    }
    None
}

impl PhysicsWorld {
    /// makes room in the charge table for every collider slot rapier has
    /// given out, and zeroes it for a new step
    pub(crate) fn reset_charges(&mut self) {
        let slots = self
            .rapier
            .colliders
            .iter()
            .map(|(handle, _)| handle.into_raw_parts().0 as usize + 1)
            .max()
            .unwrap_or(0);
        if self.charges.len() < slots {
            self.charges.resize_with(slots, || AtomicU32::new(0));
        }
        for charge in &mut self.charges {
            *charge.get_mut() = 0;
        }
    }

    /// the entities of colliders charged past the budget in the last step,
    /// with their charge, in spawn order
    pub(crate) fn crowded(&mut self) -> Vec<(Entity, u32)> {
        let mut crowded = Vec::new();
        for (handle, collider) in self.rapier.colliders.iter() {
            let slot = handle.into_raw_parts().0 as usize;
            let charged = self
                .charges
                .get_mut(slot)
                .map(|charge| *charge.get_mut())
                .unwrap_or(0);
            if charged > MAX_COLLIDER_PAIRS
                && let Some(entity) = PhysicsWorld::entity_of(collider.user_data)
            {
                crowded.push((entity, charged));
            }
        }
        crowded.sort_unstable_by_key(|(entity, _)| crate::contacts::spawn_order(entity));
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
pub(crate) fn remove_from_physics(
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
