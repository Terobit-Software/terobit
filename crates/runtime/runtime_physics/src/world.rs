//! the rapier world and which entity is which rapier object

use bevy_ecs::entity::{Entity, EntityHashMap};
use bevy_ecs::resource::Resource;
use bevy_math::{Quat, Vec3};
use bevy_transform::components::Transform;
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::{ColliderHandle, RigidBodyHandle};

use crate::components::{BodyKind, PhysicsVelocity};

/// a pose in Bevy's types: what physics writes to a `Transform`
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TickPose {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl TickPose {
    pub fn of(transform: &Transform) -> Self {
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
    pub fn write(&self, transform: &mut Transform) {
        transform.translation = self.translation;
        transform.rotation = self.rotation;
    }

    /// rapier's pose. None if anything isn't finite or the rotation can't be
    /// normalized, so a bad `Transform` never reaches rapier. rapier and Bevy
    /// use different glam versions, so it goes through arrays
    pub fn to_rapier(self) -> Option<Pose> {
        let translation = Vector::from_array(self.translation.to_array());
        let rotation = Rotation::from_array(self.rotation.to_array());
        if !translation.is_finite() || !rotation.is_finite() {
            return None;
        }
        // a zero or tiny quaternion has no direction to normalize to
        if rotation.length() < 1e-6 {
            return None;
        }
        let rotation = rotation.normalize();
        Some(Pose::from_parts(translation, rotation))
    }

    pub fn from_rapier(pose: &Pose) -> Self {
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
pub(crate) struct BodyEntry {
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
    /// teleports applied, for tests
    #[cfg(test)]
    pub(crate) teleports: u32,
}

impl PhysicsWorld {
    /// rapier's sets, pipeline, broad and narrow phase, islands, joints, CCD
    /// solver and integration parameters. read only: changes go through the
    /// components
    pub fn rapier(&self) -> &rapier3d::prelude::PhysicsWorld {
        &self.rapier
    }

    pub fn body_handle(&self, entity: Entity) -> Option<RigidBodyHandle> {
        self.bodies.get(&entity).map(|entry| entry.handle)
    }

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
pub(crate) fn user_data(entity: Entity) -> u128 {
    u128::from(entity.to_bits())
}
