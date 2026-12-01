//! the rapier world and which entity is which rapier object

use std::collections::HashMap;
use std::time::Duration;

use bevy_ecs::entity::{Entity, EntityHashMap};
use bevy_ecs::resource::Resource;
use bevy_math::{Quat, Vec3};
use bevy_transform::components::Transform;
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::{ColliderHandle, RigidBodyHandle};

use crate::components::{BodyKind, PhysicsVelocity};
use crate::contacts::{ContactEvent, RemovedCollider};

/// a pose in Bevy's types: what physics writes to a `Transform`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickPose {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl TickPose {
    pub const fn of(transform: &Transform) -> Self {
        Self {
            translation: transform.translation,
            rotation: transform.rotation,
        }
    }

    /// whether `transform` holds exactly this pose. scale isn't compared
    pub fn is_in(&self, transform: &Transform) -> bool {
        transform.translation == self.translation && transform.rotation == self.rotation
    }

    /// writes this pose into `transform`, keeping its scale
    pub const fn write(&self, transform: &mut Transform) {
        transform.translation = self.translation;
        transform.rotation = self.rotation;
    }

    /// rapier's pose. None if anything isn't finite, the translation is
    /// past `MAX_POSITION`, or the rotation can't be normalized, so a bad
    /// `Transform` never reaches rapier. rapier and Bevy use different glam
    /// versions, so it goes through arrays
    pub fn to_rapier(self) -> Option<Pose> {
        if crate::guard::pose_problem(self.translation.to_array(), self.rotation.to_array())
            .is_some()
        {
            return None;
        }
        let translation = Vector::from_array(self.translation.to_array());
        let rotation = Rotation::from_array(self.rotation.to_array());
        // a zero or tiny quaternion has no direction to normalize to
        if rotation.length() < 1e-6 {
            return None;
        }
        let rotation = rotation.normalize();
        Some(Pose::from_parts(translation, rotation))
    }

    pub const fn from_rapier(pose: &Pose) -> Self {
        Self {
            translation: Vec3::from_array(pose.translation.to_array()),
            rotation: Quat::from_array(pose.rotation.to_array()),
        }
    }

    /// `alpha` of the way from `self` to `to`
    pub fn lerp(&self, to: &Self, alpha: f32) -> Self {
        Self {
            translation: self.translation.lerp(to.translation, alpha),
            rotation: self.rotation.slerp(to.rotation, alpha),
        }
    }
}

/// one body: its rapier handle and the poses interpolation and teleport
/// detection need
#[derive(Debug, Clone, Copy)]
pub struct BodyEntry {
    pub handle: RigidBodyHandle,
    /// the kind rapier has, to see which fields changed
    pub kind: BodyKind,
    /// the pose at the end of the tick before last, for interpolation
    pub previous: TickPose,
    /// the pose at the end of the last tick
    pub current: TickPose,
    /// the pose physics last wrote into the `Transform`, by the sync or by
    /// interpolation. a `Transform` that differs was written by something
    /// else: a teleport
    pub written: TickPose,
    /// the velocity physics last wrote into the body's `PhysicsVelocity`, or
    /// last took from it. one that differs was written by something else and
    /// is the body's new velocity
    pub velocity: Option<PhysicsVelocity>,
}

/// everything rapier simulates, and which entity is which body and collider.
/// rapier's `user_data` on each body and collider holds its entity's bits
#[derive(Resource, Default)]
pub struct PhysicsWorld {
    pub(crate) rapier: rapier3d::prelude::PhysicsWorld,
    pub(crate) bodies: EntityHashMap<BodyEntry>,
    pub(crate) colliders: EntityHashMap<ColliderHandle>,
    /// colliders removed since the last step, whose stops that step reports
    pub(crate) removed_colliders: HashMap<ColliderHandle, RemovedCollider>,
    /// the last step's contact events, sorted and capped
    pub(crate) contact_events: Vec<ContactEvent>,
    /// events the last step had past the cap
    pub(crate) contact_events_dropped: u32,
    /// steps run since the world was made
    pub(crate) steps: u64,
    /// pairs each collider slot was charged for after the last step, see
    /// `PhysicsWorld::crowded`. kept to reuse its allocation
    pub(crate) charges: Vec<u32>,
    /// entities physics removed for being crowded, non-finite or out of
    /// bounds, since the world was made
    pub(crate) removals: u64,
    /// how long the last rapier step took
    pub(crate) last_step: Duration,
    /// the fixed colliders' trees for the crowd check
    pub(crate) crowd: crate::crowd::CrowdIndex,
    /// set by a harness that runs without `SyncOut`
    /// (`test_support::add_physics` without write back): the crowd check
    /// and removals are off, since they change components the harness
    /// predicts
    pub(crate) no_removals: bool,
    /// tests only: the crowd check is off, so the count after the step is
    /// what finds a crowd
    #[cfg(test)]
    pub(crate) skip_crowd_check: bool,
    /// teleports applied, for tests
    #[cfg(test)]
    pub(crate) teleports: u32,
}

impl PhysicsWorld {
    /// rapier's sets, pipeline, broad and narrow phase, islands, joints, CCD
    /// solver and integration parameters. read only: changes go through the
    /// components
    pub const fn rapier(&self) -> &rapier3d::prelude::PhysicsWorld {
        &self.rapier
    }

    /// the rapier handle of `entity`'s body, if it has one
    pub fn body_handle(&self, entity: Entity) -> Option<RigidBodyHandle> {
        self.bodies.get(&entity).map(|entry| entry.handle)
    }

    /// the rapier handle of `entity`'s collider, if it has one
    pub fn collider_handle(&self, entity: Entity) -> Option<ColliderHandle> {
        self.colliders.get(&entity).copied()
    }

    /// bodies the sync made, the same as rapier's body count
    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// colliders the sync made, the same as rapier's collider count
    pub fn collider_count(&self) -> usize {
        self.colliders.len()
    }

    /// the contact and sensor events of the last step, between colliders
    /// where at least one reports events: stops first, then starts, each
    /// by the pair's spawn order, at most `MAX_CONTACT_EVENTS_PER_TICK`.
    /// valid from `SyncOut` of a tick until the next tick's step clears it
    pub fn contact_events(&self) -> &[ContactEvent] {
        &self.contact_events
    }

    /// how many of the last step's events were past the cap and dropped
    pub const fn contact_events_dropped(&self) -> u32 {
        self.contact_events_dropped
    }

    /// steps run since the world was made, so a reader can tell a new
    /// tick's [`contact_events`](Self::contact_events) from ones it saw
    pub const fn steps(&self) -> u64 {
        self.steps
    }

    /// entities physics has removed from itself for being crowded,
    /// non-finite or out of bounds since the world was made
    pub const fn removals(&self) -> u64 {
        self.removals
    }

    /// how long the last rapier step took, wall clock. not deterministic:
    /// for watchdogs and benches, never for simulation
    pub const fn last_step_duration(&self) -> Duration {
        self.last_step
    }

    /// the entity a rapier body or collider belongs to, from its `user_data`
    pub fn entity_of(user_data: u128) -> Option<Entity> {
        u64::try_from(user_data)
            .ok()
            .and_then(Entity::try_from_bits)
    }

    /// the pose at the end of the last two ticks of the body on `entity`
    #[cfg(test)]
    pub(crate) fn tick_poses(&self, entity: Entity) -> Option<(TickPose, TickPose)> {
        self.bodies
            .get(&entity)
            .map(|entry| (entry.previous, entry.current))
    }
}

/// what rapier's `user_data` holds for `entity`
pub fn user_data(entity: Entity) -> u128 {
    u128::from(entity.to_bits())
}
