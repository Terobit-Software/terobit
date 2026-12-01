//! scene queries: rays, shape casts and overlaps against the colliders
//! physics knows, returning entities. nothing here knows about modules.
//!
//! a query reads rapier's state as the last `SyncOut` left it, so it sees
//! the end of the last tick: bodies and colliders added, moved or changed
//! since (in pre-physics, by commands or host code) aren't in it until the
//! next step. removals are seen at once, since their rapier objects go the
//! moment the component does.
//!
//! every request is checked when it is built, like the components, so a
//! query never hands rapier a value it can't take

use std::cmp::Ordering;

use bevy_ecs::entity::Entity;
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::parry::query::{Ray, ShapeCastOptions};
use rapier3d::prelude::{
    Collider, ColliderHandle, Group, InteractionGroups, InteractionTestMode, QueryFilter,
    QueryFilterFlags, SharedShape,
};
use runtime_consts::physics::{MAX_QUERY_HITS, MAX_RAY_LENGTH};
use snafu::{ResultExt, Snafu, ensure};

use crate::components::{ColliderShape, CollisionGroups, PhysicsCollider, PhysicsValueError};
use crate::world::PhysicsWorld;

/// a query request that isn't allowed
#[derive(Debug, Snafu, PartialEq)]
#[snafu(visibility(pub(crate)))]
pub enum QueryRequestError {
    #[snafu(display("`{field}` has a part that isn't finite"))]
    NotFinite { field: &'static str },

    #[snafu(display("the direction is zero or too short to point anywhere"))]
    ZeroDirection,

    #[snafu(display("max distance {max_distance} isn't from 0 to {MAX_RAY_LENGTH}"))]
    BadDistance { max_distance: f32 },

    #[snafu(display("the rotation is zero or too short to normalize"))]
    BadRotation,

    #[snafu(display("the query shape isn't allowed"))]
    BadShape { source: PhysicsValueError },
}

fn finite(field: &'static str, value: &[f32]) -> Result<(), QueryRequestError> {
    ensure!(
        value.iter().all(|v| v.is_finite()),
        NotFiniteSnafu { field }
    );
    Ok(())
}

/// `direction` normalized, or an error if it can't be
fn unit(direction: [f32; 3]) -> Result<[f32; 3], QueryRequestError> {
    finite("direction", &direction)?;
    let v = Vector::from_array(direction);
    // tiny directions normalize to garbage
    ensure!(v.length() >= 1e-6, ZeroDirectionSnafu);
    Ok(v.normalize().to_array())
}

fn distance(max_distance: f32) -> Result<f32, QueryRequestError> {
    ensure!(
        max_distance.is_finite() && (0.0..=MAX_RAY_LENGTH).contains(&max_distance),
        BadDistanceSnafu { max_distance }
    );
    Ok(max_distance)
}

/// what a query may hit
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryFilterSpec {
    /// hits colliders whose memberships share a bit with `groups.filter`,
    /// and whose filter shares a bit with `groups.memberships`, the same
    /// test colliders use with each other
    pub groups: CollisionGroups,
    /// whether sensors are hit
    pub sensors: bool,
    /// one entity whose colliders are never hit, e.g. the shooter
    pub exclude: Option<Entity>,
}

impl Default for QueryFilterSpec {
    /// every group, sensors included, nothing excluded
    fn default() -> Self {
        Self {
            groups: CollisionGroups::default(),
            sensors: true,
            exclude: None,
        }
    }
}

/// a query shape at a pose, checked
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueryShape {
    shape: ColliderShape,
    position: [f32; 3],
    rotation: [f32; 4],
}

impl QueryShape {
    /// `shape` at `position`, turned by `rotation` (`[x, y, z, w]`, normalized
    /// here). the shape's sizes are checked by the collider constructors
    pub fn new(
        shape: ColliderShape,
        position: [f32; 3],
        rotation: [f32; 4],
    ) -> Result<Self, QueryRequestError> {
        let shape = checked_shape(shape)?;
        finite("position", &position)?;
        finite("rotation", &rotation)?;
        let r = Rotation::from_array(rotation);
        ensure!(r.length() >= 1e-6, BadRotationSnafu);
        Ok(Self {
            shape,
            position,
            rotation: r.normalize().to_array(),
        })
    }

    pub fn shape(&self) -> ColliderShape {
        self.shape
    }

    fn pose(&self) -> Pose {
        Pose::from_parts(
            Vector::from_array(self.position),
            Rotation::from_array(self.rotation),
        )
    }
}

/// `shape` if a collider could have it
fn checked_shape(shape: ColliderShape) -> Result<ColliderShape, QueryRequestError> {
    let collider = match shape {
        ColliderShape::Cuboid {
            half_extents: [x, y, z],
        } => PhysicsCollider::cuboid(x, y, z),
        ColliderShape::Sphere { radius } => PhysicsCollider::sphere(radius),
        ColliderShape::Capsule {
            half_height,
            radius,
        } => PhysicsCollider::capsule(half_height, radius),
        ColliderShape::Cylinder {
            half_height,
            radius,
        } => PhysicsCollider::cylinder(half_height, radius),
    };
    Ok(collider.context(BadShapeSnafu)?.shape())
}

/// rapier's shape for a checked `shape`
pub(crate) fn shared_shape(shape: ColliderShape) -> SharedShape {
    match shape {
        ColliderShape::Cuboid {
            half_extents: [x, y, z],
        } => SharedShape::cuboid(x, y, z),
        ColliderShape::Sphere { radius } => SharedShape::ball(radius),
        ColliderShape::Capsule {
            half_height,
            radius,
        } => SharedShape::capsule_y(half_height, radius),
        ColliderShape::Cylinder {
            half_height,
            radius,
        } => SharedShape::cylinder(half_height, radius),
    }
}

/// a ray from `origin` along `direction` (normalized) for up to
/// `max_distance` meters
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayRequest {
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
    solid: bool,
    filter: QueryFilterSpec,
}

impl RayRequest {
    /// `solid`: a ray starting inside a shape hits it at distance 0. hollow
    /// (`false`): it hits the shape's surface on the way out
    pub fn new(
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        solid: bool,
        filter: QueryFilterSpec,
    ) -> Result<Self, QueryRequestError> {
        finite("origin", &origin)?;
        Ok(Self {
            origin,
            direction: unit(direction)?,
            max_distance: distance(max_distance)?,
            solid,
            filter,
        })
    }

    pub fn direction(&self) -> [f32; 3] {
        self.direction
    }

    fn ray(&self) -> Ray {
        Ray::new(
            Vector::from_array(self.origin),
            Vector::from_array(self.direction),
        )
    }
}

/// a shape swept from its pose along `direction` (normalized) for up to
/// `max_distance` meters, without turning
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeCastRequest {
    shape: QueryShape,
    direction: [f32; 3],
    max_distance: f32,
    filter: QueryFilterSpec,
}

impl ShapeCastRequest {
    pub fn new(
        shape: QueryShape,
        direction: [f32; 3],
        max_distance: f32,
        filter: QueryFilterSpec,
    ) -> Result<Self, QueryRequestError> {
        Ok(Self {
            shape,
            direction: unit(direction)?,
            max_distance: distance(max_distance)?,
            filter,
        })
    }
}

/// every collider touching a shape at a pose
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlapRequest {
    shape: QueryShape,
    filter: QueryFilterSpec,
}

impl OverlapRequest {
    pub fn new(shape: QueryShape, filter: QueryFilterSpec) -> Self {
        Self { shape, filter }
    }
}

/// one thing a query hit
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueryHit {
    pub entity: Entity,
    /// where it was hit, in world space. for an overlap, the hit collider's
    /// center
    pub point: [f32; 3],
    /// the hit surface's outward normal in world space. zero for an overlap,
    /// and for a solid ray or a cast that starts inside the shape
    pub normal: [f32; 3],
    /// how far along the ray or cast the hit is, in meters. 0 for an overlap
    pub distance: f32,
}

/// the order hits come back in: nearest first, ties by spawn order (entity
/// index, then generation), so the same world gives the same list. not
/// `Entity`'s own `Ord`, whose bits run against spawn order
fn hit_order(a: &QueryHit, b: &QueryHit) -> Ordering {
    a.distance.total_cmp(&b.distance).then_with(|| {
        (a.entity.index_u32(), a.entity.generation().to_bits())
            .cmp(&(b.entity.index_u32(), b.entity.generation().to_bits()))
    })
}

/// sorts `hits` and keeps the first `MAX_QUERY_HITS`
fn finish(mut hits: Vec<QueryHit>) -> Vec<QueryHit> {
    hits.sort_unstable_by(hit_order);
    hits.truncate(MAX_QUERY_HITS as usize);
    hits
}

fn entity_of(collider: &Collider) -> Option<Entity> {
    PhysicsWorld::entity_of(collider.user_data)
}

impl PhysicsWorld {
    /// runs `f` with rapier's filter for `spec`
    fn with_filter<R>(&self, spec: &QueryFilterSpec, f: impl FnOnce(QueryFilter<'_>) -> R) -> R {
        let exclude = spec.exclude;
        let not_excluded =
            move |_: ColliderHandle, collider: &Collider| entity_of(collider) != exclude;
        let mut filter = QueryFilter::default().groups(InteractionGroups::new(
            Group::from_bits_retain(spec.groups.memberships),
            Group::from_bits_retain(spec.groups.filter),
            InteractionTestMode::And,
        ));
        if !spec.sensors {
            filter.flags |= QueryFilterFlags::EXCLUDE_SENSORS;
        }
        if exclude.is_some() {
            filter = filter.predicate(&not_excluded);
        }
        f(filter)
    }

    fn collider_entity(&self, handle: ColliderHandle) -> Option<Entity> {
        self.rapier.colliders.get(handle).and_then(entity_of)
    }

    /// the nearest collider the ray hits, if any
    pub fn raycast(&self, request: &RayRequest) -> Option<QueryHit> {
        let ray = request.ray();
        let (handle, hit) = self.with_filter(&request.filter, |filter| {
            self.rapier
                .cast_ray_and_get_normal(&ray, request.max_distance, request.solid, filter)
        })?;
        Some(QueryHit {
            entity: self.collider_entity(handle)?,
            point: ray.point_at(hit.time_of_impact).to_array(),
            normal: hit.normal.to_array(),
            distance: hit.time_of_impact,
        })
    }

    /// every collider the ray passes through, nearest first, at most
    /// `MAX_QUERY_HITS`
    pub fn raycast_all(&self, request: &RayRequest) -> Vec<QueryHit> {
        let ray = request.ray();
        let hits = self.with_filter(&request.filter, |filter| {
            self.rapier
                .intersect_ray(ray, request.max_distance, request.solid, filter)
                .filter_map(|(_, collider, hit)| {
                    Some(QueryHit {
                        entity: entity_of(collider)?,
                        point: ray.point_at(hit.time_of_impact).to_array(),
                        normal: hit.normal.to_array(),
                        distance: hit.time_of_impact,
                    })
                })
                .collect()
        });
        finish(hits)
    }

    /// the first collider the shape hits as it sweeps, if any. a shape that
    /// starts touching something hits it at distance 0
    pub fn shapecast(&self, request: &ShapeCastRequest) -> Option<QueryHit> {
        let shape = shared_shape(request.shape.shape);
        let pose = request.shape.pose();
        let options = ShapeCastOptions {
            max_time_of_impact: request.max_distance,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let (handle, hit) = self.with_filter(&request.filter, |filter| {
            self.rapier.cast_shape(
                &pose,
                Vector::from_array(request.direction),
                &*shape,
                options,
                filter,
            )
        })?;
        Some(QueryHit {
            entity: self.collider_entity(handle)?,
            point: hit.witness1.to_array(),
            normal: hit.normal1.to_array(),
            distance: hit.time_of_impact,
        })
    }

    /// every collider touching the shape, ordered by spawn order, at most
    /// `MAX_QUERY_HITS`
    pub fn overlap(&self, request: &OverlapRequest) -> Vec<QueryHit> {
        let shape = shared_shape(request.shape.shape);
        let pose = request.shape.pose();
        let hits = self.with_filter(&request.filter, |filter| {
            self.rapier
                .intersect_shape(pose, &*shape, filter)
                .filter_map(|(_, collider)| {
                    Some(QueryHit {
                        entity: entity_of(collider)?,
                        point: collider.position().translation.to_array(),
                        normal: [0.0; 3],
                        distance: 0.0,
                    })
                })
                .collect()
        });
        finish(hits)
    }
}
