//! contact and sensor events: which colliders started and stopped touching
//! in a tick.
//!
//! only colliders built with [`PhysicsCollider::with_report_events`] make
//! rapier track events, through `ActiveEvents::COLLISION_EVENTS`. rapier
//! reports a pair when either collider has it, so each event says which of
//! the two asked.
//!
//! [`step`](crate::sync) hands rapier a [`Collector`] that buffers each event
//! with its entities, then sorts the tick's events and caps them at
//! [`MAX_CONTACT_EVENTS_PER_TICK`] into [`PhysicsWorld::contact_events`]. the
//! list lives until the next step, so it is read after `SyncOut`.
//!
//! a collider removed while touching something gives a stop in the next
//! step, after it is gone from rapier, so its entity can't be read from
//! rapier any more. the removal observer keeps its entity in the world's
//! removed collider map until that step
//!
//! [`PhysicsCollider::with_report_events`]: crate::PhysicsCollider::with_report_events

use std::collections::HashMap;
use std::sync::Mutex;

use bevy_ecs::entity::Entity;
use rapier3d::prelude::{
    ActiveEvents, ColliderHandle, ColliderSet, CollisionEvent, CollisionEventFlags, ContactPair,
    EventHandler, RigidBodySet, SoftBodySet, SoftBodyTearEvent,
};
use runtime_consts::physics::{MAX_CONTACT_EVENTS_PER_TICK, MAX_POSITION};

use crate::world::PhysicsWorld;

/// whether two colliders started or stopped touching
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContactKind {
    /// they began touching this step
    Started,
    /// they stopped touching this step
    Stopped,
}

/// where two solid colliders first touched
///
/// the deepest contact point, halfway between the two surfaces, and the unit
/// contact normal, pointing from [`ContactEvent::a`] toward
/// [`ContactEvent::b`], both in world space as the narrow phase found them
/// during the step
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactPoint {
    /// the contact point, in world space
    pub point: [f32; 3],
    /// the unit normal, from `a` toward `b`
    pub normal: [f32; 3],
}

/// two colliders that started or stopped touching in the last step
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent per-event flags, mirrored into the guest ABI"
)]
pub struct ContactEvent {
    /// whether they started or stopped touching
    pub kind: ContactKind,
    /// the entity of one collider, the one spawned first
    pub a: Entity,
    /// the entity of the other collider
    pub b: Entity,
    /// whether `a`'s collider asked for events
    pub a_reports: bool,
    /// whether `b`'s collider asked for events
    pub b_reports: bool,
    /// one of the two is a sensor
    pub sensor: bool,
    /// a stop because one of the two colliders was removed: its component,
    /// or its entity despawned, possibly already gone from the world
    pub removed: bool,
    /// on starts between two solid colliders only: a sensor computes no
    /// contacts, and a stop has none left
    pub contact: Option<ContactPoint>,
}

impl ContactEvent {
    /// the order a tick's events are kept in: stops, then starts (a removal
    /// is noticed at the start of the step, before any new touch), each by
    /// the pair's spawn order
    const fn sort_key(&self) -> (u8, (u32, u32), (u32, u32)) {
        let kind = match self.kind {
            ContactKind::Stopped => 0,
            ContactKind::Started => 1,
        };
        (kind, spawn_order(self.a), spawn_order(self.b))
    }
}

/// by index, then generation: the order entities were spawned in. not
/// `Entity`'s own `Ord`, whose bits run against spawn order
pub const fn spawn_order(entity: Entity) -> (u32, u32) {
    (entity.index_u32(), entity.generation().to_bits())
}

/// a collider removed since the last step: its entity and whether it
/// reported events, for the stop the next step gives
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedCollider {
    pub entity: Entity,
    pub reports: bool,
}

/// one collider of an event: its entity and whether it reports events
fn side(
    colliders: &ColliderSet,
    removed: &HashMap<ColliderHandle, RemovedCollider>,
    handle: ColliderHandle,
) -> Option<(Entity, bool)> {
    colliders.get(handle).map_or_else(
        || removed.get(&handle).map(|r| (r.entity, r.reports)),
        |collider| {
            PhysicsWorld::entity_of(collider.user_data).map(|entity| {
                (
                    entity,
                    collider
                        .active_events()
                        .contains(ActiveEvents::COLLISION_EVENTS),
                )
            })
        },
    )
}

/// the deepest contact of a pair that just started touching, with the normal
/// pointing from collider 1 toward collider 2. None if rapier has no contact,
/// or it isn't finite or is past `MAX_POSITION`: the event still arrives,
/// without a point
fn contact_point(colliders: &ColliderSet, pair: &ContactPair) -> Option<ContactPoint> {
    let (manifold, contact) = pair.find_deepest_contact()?;
    let pose1 = colliders.get(pair.collider1)?.position();
    let pose2 = colliders.get(pair.collider2)?.position();
    let p1 = pose1.transform_point(contact.local_p1);
    let p2 = pose2.transform_point(contact.local_p2);
    let point = (p1 + p2) * 0.5;
    let normal = manifold.data.normal;
    if !point.is_finite() || !normal.is_finite() || normal.length() < 0.5 {
        return None;
    }
    if point.to_array().iter().any(|v| v.abs() > MAX_POSITION) {
        return None;
    }
    Some(ContactPoint {
        point: point.to_array(),
        normal: normal.normalize().to_array(),
    })
}

/// rapier's event handler for one step: buffers every collision event with
/// its entities. rapier calls it through `&self` and may need it `Sync`, so
/// the buffer is behind a mutex no one else touches
pub struct Collector<'a> {
    removed: &'a HashMap<ColliderHandle, RemovedCollider>,
    events: Mutex<Vec<ContactEvent>>,
}

impl<'a> Collector<'a> {
    pub const fn new(removed: &'a HashMap<ColliderHandle, RemovedCollider>) -> Self {
        Self {
            removed,
            events: Mutex::new(Vec::new()),
        }
    }

    /// the step's events, sorted and capped, and how many were dropped
    pub fn finish(self) -> (Vec<ContactEvent>, u32) {
        let mut events = self
            .events
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        events.sort_by_key(ContactEvent::sort_key);
        let cap = MAX_CONTACT_EVENTS_PER_TICK as usize;
        let dropped = events.len().saturating_sub(cap);
        events.truncate(cap);
        (events, u32::try_from(dropped).unwrap_or(u32::MAX))
    }

    fn push(&self, event: ContactEvent) {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        events.push(event);
    }
}

impl EventHandler for Collector<'_> {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        colliders: &ColliderSet,
        event: CollisionEvent,
        contact_pair: Option<&ContactPair>,
    ) {
        let (kind, h1, h2, flags) = match event {
            CollisionEvent::Started(h1, h2, flags) => (ContactKind::Started, h1, h2, flags),
            CollisionEvent::Stopped(h1, h2, flags) => (ContactKind::Stopped, h1, h2, flags),
        };
        let (Some((e1, r1)), Some((e2, r2))) = (
            side(colliders, self.removed, h1),
            side(colliders, self.removed, h2),
        ) else {
            tracing::debug!("Contact event between colliders with no entity, dropping it");
            return;
        };
        let sensor = flags.contains(CollisionEventFlags::SENSOR);
        let contact = match (kind, sensor, contact_pair) {
            (ContactKind::Started, false, Some(pair)) => contact_point(colliders, pair),
            _ => None,
        };
        // a is the one spawned first; the normal points from a to b
        let swap = spawn_order(e2) < spawn_order(e1);
        let (a, a_reports, b, b_reports) = if swap {
            (e2, r2, e1, r1)
        } else {
            (e1, r1, e2, r2)
        };
        let contact = contact.map(|c| ContactPoint {
            point: c.point,
            normal: if swap { c.normal.map(|n| -n) } else { c.normal },
        });
        self.push(ContactEvent {
            kind,
            a,
            b,
            a_reports,
            b_reports,
            sensor,
            removed: flags.contains(CollisionEventFlags::REMOVED),
            contact,
        });
    }

    fn handle_contact_force_event(
        &self,
        _dt: f32,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        _contact_pair: &ContactPair,
        _total_force_magnitude: f32,
    ) {
    }

    fn handle_soft_body_tear_event(&self, _soft_bodies: &SoftBodySet, _event: &SoftBodyTearEvent) {}
}
