//! fuzz harness for physics on its own, no sandbox or wasm: the
//! `physics_ops` cargo-fuzz target and the replay tests run it.
//!
//! an input is a list of [`Op`]s in a small byte format of its own (see
//! [`decode`] and [`encode`]), so seed scenes can be written exactly. ops
//! spawn and despawn entities; add, change and remove bodies, colliders,
//! velocities, forces and impulses; teleport through the `Transform`;
//! tick, change the tick rate and gravity; and run every query against a
//! budget. values go through the validated constructors, and a value they
//! refuse is skipped; floats lean towards the limits (the smallest and
//! largest shape, the speed and force caps, the edge of the world).
//!
//! after every tick [`run`] checks, and panics on the first that fails:
//!
//! - the entity and handle maps agree with rapier's sets
//!   ([`assert_consistent`](crate::test_support::assert_consistent))
//! - no rapier body has a pose or velocity that isn't finite, or a pose
//!   past `MAX_POSITION`, and no `Transform` of an entity with physics or
//!   `PhysicsVelocity` does, unless the harness wrote that `Transform`
//! - the contact events are within `MAX_CONTACT_EVENTS_PER_TICK` and every
//!   contact point is finite and within bounds
//! - no collider rapier kept has more contact pairs than `MAX_COLLIDER_PAIRS`
//!   colliders its size or larger could give it
//!
//! and after every query, that each hit is finite. a panic anywhere, rapier
//! included, is a crash.
//!
//! built for tests and with the `fuzzing` feature only

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use std::collections::HashSet;

use bevy_ecs::prelude::{Entity, With, World};
use bevy_math::{Quat, Vec3};
use bevy_time::{Fixed, Time};
use bevy_transform::components::Transform;
use runtime_consts::physics::{
    MAX_ANGULAR_SPEED, MAX_COLLIDER_PAIRS, MAX_CONTACT_EVENTS_PER_TICK, MAX_DAMPING, MAX_DENSITY,
    MAX_FORCE, MAX_FRICTION, MAX_GRAVITY_SCALE, MAX_IMPULSE, MAX_LINEAR_SPEED, MAX_POSITION,
    MAX_RAY_LENGTH, MAX_SHAPE_SIZE, MIN_DENSITY, MIN_SHAPE_SIZE,
};

use crate::{
    BodyKind, ColliderShape, CollisionGroups, LockedAxes, OverlapRequest, PhysicsBody,
    PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsSettings,
    PhysicsVelocity, PhysicsWorld, QueryBudget, QueryFilterSpec, QueryHit, QueryShape, RayRequest,
    ShapeCastRequest, test_support,
};

/// most entities one input spawns, so a case runs in milliseconds
const MAX_ENTITIES: usize = 256;
/// most ops one input runs
const MAX_OPS: usize = 512;
/// most physics ticks one input runs
const MAX_TICKS: u32 = 240;
/// most bodies one `Pile` op spawns at one point
const MAX_PILE: u8 = 96;

/// the values a [`F::Special`] picks: the edges of every limit, and the
/// floats that break things
const SPECIAL: [f32; 24] = [
    0.0,
    -0.0,
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    1e-40,
    f32::MAX,
    f32::MIN_POSITIVE,
    MIN_SHAPE_SIZE,
    MAX_SHAPE_SIZE,
    MAX_LINEAR_SPEED * 0.999,
    MAX_ANGULAR_SPEED * 0.999,
    MAX_FORCE * 0.999,
    MAX_IMPULSE * 0.999,
    MAX_POSITION,
    -MAX_POSITION,
    MAX_POSITION * 0.999,
    MIN_DENSITY,
    MAX_DENSITY,
    MAX_GRAVITY_SCALE,
    -MAX_GRAVITY_SCALE,
    MAX_DAMPING,
    MAX_FRICTION,
    MAX_RAY_LENGTH,
];

/// a float, encoded so most land on useful values
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum F {
    /// `n / 4`, from -32 to 31.75
    Small(i8),
    Bits(u32),
    /// one of [`SPECIAL`]
    Special(u8),
    /// `n / 255 * 2 - 1`, times 1,000: anywhere from -1 km to 1 km
    Wide(u8),
}

impl F {
    #[must_use]
    pub fn get(self) -> f32 {
        match self {
            Self::Small(n) => f32::from(n) / 4.0,
            Self::Bits(bits) => f32::from_bits(bits),
            Self::Special(s) => SPECIAL[usize::from(s) % SPECIAL.len()],
            Self::Wide(n) => f32::mul_add(f32::from(n) / 255.0, 2.0, -1.0) * 1_000.0,
        }
    }

    /// the nearest `Small` for `v`, for seeds
    #[must_use]
    pub fn small(v: f32) -> Self {
        Self::Small((v * 4.0).round().clamp(-128.0, 127.0) as i8)
    }
}

/// a rigid body's fields
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Body {
    /// kind (low 2 bits), CCD (bit 2), can't sleep (bit 3), and the locked
    /// axes (bits 4 to 7, rotation then x translation)
    pub flags: u8,
    pub gravity_scale: F,
    pub damping: [F; 2],
}

/// a collider's fields
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Collider {
    /// shape (low 2 bits), sensor (bit 2), reports events (bit 3), in no
    /// group (bit 4)
    pub flags: u8,
    pub size: [F; 3],
    pub density: F,
    pub friction: F,
    pub restitution: F,
}

/// a query
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query {
    /// kind (low 2 bits), solid (bit 2), sensors (bit 3), exclude (bit 4),
    /// shape (bits 5 and 6)
    pub flags: u8,
    pub origin: [F; 3],
    pub direction: [F; 3],
    pub distance: F,
    pub size: [F; 3],
    pub exclude: u8,
    /// colliders it may reach, in hundreds
    pub budget: u8,
}

/// one step of a case
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Spawn {
        at: [F; 3],
        body: Option<Body>,
        collider: Option<Collider>,
        velocity: Option<[F; 6]>,
    },
    Despawn(u8),
    SetBody(u8, Body),
    RemoveBody(u8),
    SetCollider(u8, Collider),
    RemoveCollider(u8),
    SetVelocity(u8, [F; 6]),
    RemoveVelocity(u8),
    SetForce(u8, [F; 6]),
    RemoveForce(u8),
    Impulse(u8, [F; 6]),
    /// a `Transform` write: translation and rotation
    Teleport(u8, [F; 3], [F; 4]),
    /// 1 to 4 ticks
    Tick(u8),
    /// a new tick rate, and gravity
    Settings(u16, [F; 3]),
    Query(Query),
    /// `count` dynamic bodies with the same collider at one point
    Pile {
        count: u8,
        at: [F; 3],
        collider: Collider,
    },
}

/// reads the format: past the end every read is zero
struct Reader<'a> {
    data: &'a [u8],
}

impl Reader<'_> {
    const fn u8(&mut self) -> u8 {
        match self.data.split_first() {
            Some((first, rest)) => {
                self.data = rest;
                *first
            }
            None => 0,
        }
    }

    const fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.u8(), self.u8()])
    }

    const fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }

    const fn f(&mut self) -> F {
        match self.u8() % 4 {
            0 => F::Small(self.u8() as i8),
            1 => F::Bits(self.u32()),
            2 => F::Special(self.u8()),
            _ => F::Wide(self.u8()),
        }
    }

    fn fs<const N: usize>(&mut self) -> [F; N] {
        std::array::from_fn(|_| self.f())
    }

    fn body(&mut self) -> Body {
        Body {
            flags: self.u8(),
            gravity_scale: self.f(),
            damping: self.fs(),
        }
    }

    fn collider(&mut self) -> Collider {
        Collider {
            flags: self.u8(),
            size: self.fs(),
            density: self.f(),
            friction: self.f(),
            restitution: self.f(),
        }
    }

    fn query(&mut self) -> Query {
        Query {
            flags: self.u8(),
            origin: self.fs(),
            direction: self.fs(),
            distance: self.f(),
            size: self.fs(),
            exclude: self.u8(),
            budget: self.u8(),
        }
    }

    fn op(&mut self) -> Op {
        match self.u8() % 16 {
            0 => {
                let has = self.u8();
                let at = self.fs();
                Op::Spawn {
                    at,
                    body: (has & 1 != 0).then(|| self.body()),
                    collider: (has & 2 != 0).then(|| self.collider()),
                    velocity: (has & 4 != 0).then(|| self.fs()),
                }
            }
            1 => Op::Despawn(self.u8()),
            2 => Op::SetBody(self.u8(), self.body()),
            3 => Op::RemoveBody(self.u8()),
            4 => Op::SetCollider(self.u8(), self.collider()),
            5 => Op::RemoveCollider(self.u8()),
            6 => Op::SetVelocity(self.u8(), self.fs()),
            7 => Op::RemoveVelocity(self.u8()),
            8 => Op::SetForce(self.u8(), self.fs()),
            9 => Op::RemoveForce(self.u8()),
            10 => Op::Impulse(self.u8(), self.fs()),
            11 => Op::Teleport(self.u8(), self.fs(), self.fs()),
            12 => Op::Tick(self.u8()),
            13 => Op::Settings(self.u16(), self.fs()),
            14 => Op::Query(self.query()),
            _ => Op::Pile {
                count: self.u8(),
                at: self.fs(),
                collider: self.collider(),
            },
        }
    }
}

/// the ops `bytes` encodes, at most `MAX_OPS`
#[must_use]
pub fn decode(bytes: &[u8]) -> Vec<Op> {
    let mut reader = Reader { data: bytes };
    let mut ops = Vec::new();
    while !reader.data.is_empty() && ops.len() < MAX_OPS {
        ops.push(reader.op());
    }
    ops
}

/// writes the format [`decode`] reads
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn f(&mut self, f: F) {
        match f {
            F::Small(n) => self.0.extend([0, n as u8]),
            F::Bits(bits) => {
                self.u8(1);
                self.0.extend(bits.to_le_bytes());
            }
            F::Special(s) => self.0.extend([2, s]),
            F::Wide(n) => self.0.extend([3, n]),
        }
    }

    fn fs(&mut self, fs: &[F]) {
        for f in fs {
            self.f(*f);
        }
    }

    fn body(&mut self, b: &Body) {
        self.u8(b.flags);
        self.f(b.gravity_scale);
        self.fs(&b.damping);
    }

    fn collider(&mut self, c: &Collider) {
        self.u8(c.flags);
        self.fs(&c.size);
        self.fs(&[c.density, c.friction, c.restitution]);
    }

    fn op(&mut self, op: &Op) {
        match op {
            Op::Spawn {
                at,
                body,
                collider,
                velocity,
            } => {
                self.u8(0);
                let has = u8::from(body.is_some())
                    | u8::from(collider.is_some()) << 1
                    | u8::from(velocity.is_some()) << 2;
                self.u8(has);
                self.fs(at);
                if let Some(b) = body {
                    self.body(b);
                }
                if let Some(c) = collider {
                    self.collider(c);
                }
                if let Some(v) = velocity {
                    self.fs(v);
                }
            }
            Op::Despawn(i) => self.0.extend([1, *i]),
            Op::SetBody(i, b) => {
                self.0.extend([2, *i]);
                self.body(b);
            }
            Op::RemoveBody(i) => self.0.extend([3, *i]),
            Op::SetCollider(i, c) => {
                self.0.extend([4, *i]);
                self.collider(c);
            }
            Op::RemoveCollider(i) => self.0.extend([5, *i]),
            Op::SetVelocity(i, v) => {
                self.0.extend([6, *i]);
                self.fs(v);
            }
            Op::RemoveVelocity(i) => self.0.extend([7, *i]),
            Op::SetForce(i, v) => {
                self.0.extend([8, *i]);
                self.fs(v);
            }
            Op::RemoveForce(i) => self.0.extend([9, *i]),
            Op::Impulse(i, v) => {
                self.0.extend([10, *i]);
                self.fs(v);
            }
            Op::Teleport(i, at, rotation) => {
                self.0.extend([11, *i]);
                self.fs(at);
                self.fs(rotation);
            }
            Op::Tick(n) => self.0.extend([12, *n]),
            Op::Settings(rate, gravity) => {
                self.u8(13);
                self.0.extend(rate.to_le_bytes());
                self.fs(gravity);
            }
            Op::Query(q) => {
                self.0.extend([14, q.flags]);
                self.fs(&q.origin);
                self.fs(&q.direction);
                self.f(q.distance);
                self.fs(&q.size);
                self.0.extend([q.exclude, q.budget]);
            }
            Op::Pile {
                count,
                at,
                collider,
            } => {
                self.0.extend([15, *count]);
                self.fs(at);
                self.collider(collider);
            }
        }
    }
}

/// the bytes [`decode`] turns back into `ops`
#[must_use]
pub fn encode(ops: &[Op]) -> Vec<u8> {
    let mut writer = Writer::default();
    for op in ops {
        writer.op(op);
    }
    writer.0
}

fn vec3(f: &[F; 3]) -> [f32; 3] {
    f.map(F::get)
}

fn body(b: &Body) -> Option<PhysicsBody> {
    let kind = match b.flags & 3 {
        0 => BodyKind::Dynamic,
        1 => BodyKind::Fixed,
        2 => BodyKind::KinematicPosition,
        _ => BodyKind::KinematicVelocity,
    };
    let bit = |n: u8| b.flags & (1 << n) != 0;
    PhysicsBody::new(kind)
        .with_gravity_scale(b.gravity_scale.get())
        .and_then(|body| body.with_damping(b.damping[0].get(), b.damping[1].get()))
        .ok()
        .map(|body| {
            body.with_ccd(bit(2))
                .with_can_sleep(!bit(3))
                .with_locked_axes(LockedAxes {
                    translation: [bit(7), false, false],
                    rotation: [bit(4), bit(5), bit(6)],
                })
        })
}

fn shape(flags: u8, size: &[F; 3]) -> ColliderShape {
    let [x, y, z] = vec3(size);
    match flags & 3 {
        0 => ColliderShape::Cuboid {
            half_extents: [x, y, z],
        },
        1 => ColliderShape::Sphere { radius: x },
        2 => ColliderShape::Capsule {
            half_height: x,
            radius: y,
        },
        _ => ColliderShape::Cylinder {
            half_height: x,
            radius: y,
        },
    }
}

fn collider(c: &Collider) -> Option<PhysicsCollider> {
    let built = match shape(c.flags, &c.size) {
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
    let groups = if c.flags & 16 != 0 {
        CollisionGroups {
            memberships: 1,
            filter: 0,
        }
    } else {
        CollisionGroups::default()
    };
    built
        .and_then(|collider| collider.with_density(c.density.get()))
        .and_then(|collider| collider.with_friction(c.friction.get()))
        .and_then(|collider| collider.with_restitution(c.restitution.get()))
        .ok()
        .map(|collider| {
            collider
                .with_sensor(c.flags & 4 != 0)
                .with_report_events(c.flags & 8 != 0)
                .with_groups(groups)
        })
}

fn pair(v: &[F; 6]) -> ([f32; 3], [f32; 3]) {
    let v = v.map(F::get);
    ([v[0], v[1], v[2]], [v[3], v[4], v[5]])
}

/// a world with physics, the entities the case spawned, and the ones whose
/// `Transform` it wrote with something physics must ignore
struct Case {
    world: World,
    entities: Vec<Entity>,
    tainted: HashSet<Entity>,
    ticks: u32,
}

impl Case {
    fn new() -> Self {
        let mut world = World::new();
        test_support::add_physics(&mut world, true);
        Self {
            world,
            entities: Vec::new(),
            tainted: HashSet::new(),
            ticks: 0,
        }
    }

    /// the live entity `i` picks, if any
    fn pick(&self, i: u8) -> Option<Entity> {
        if self.entities.is_empty() {
            return None;
        }
        let entity = self.entities[usize::from(i) % self.entities.len()];
        self.world.get_entity(entity).is_ok().then_some(entity)
    }

    fn insert(&mut self, i: u8, bundle: impl bevy_ecs::bundle::Bundle) {
        if let Some(entity) = self.pick(i) {
            self.world.entity_mut(entity).insert(bundle);
        }
    }

    fn remove<B: bevy_ecs::bundle::Bundle>(&mut self, i: u8) {
        if let Some(entity) = self.pick(i) {
            self.world.entity_mut(entity).remove::<B>();
        }
    }

    fn spawn(&mut self, at: [f32; 3]) -> Option<Entity> {
        if self.entities.len() >= MAX_ENTITIES {
            return None;
        }
        let mut transform = Transform::from_translation(Vec3::from_array(at));
        // a spawn's `Transform` is finite: writing one that isn't is the
        // teleports' job. one out of bounds is fine, physics puts the body
        // at the origin and writes that back
        if !transform.translation.is_finite() {
            transform.translation = Vec3::ZERO;
        }
        let entity = self.world.spawn(transform).id();
        self.entities.push(entity);
        Some(entity)
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::Spawn {
                at,
                body: b,
                collider: c,
                velocity,
            } => {
                let Some(entity) = self.spawn(vec3(at)) else {
                    return;
                };
                let mut e = self.world.entity_mut(entity);
                if let Some(b) = b.as_ref().and_then(body) {
                    e.insert(b);
                }
                if let Some(c) = c.as_ref().and_then(collider) {
                    e.insert(c);
                }
                if let Some((linear, angular)) = velocity.as_ref().map(pair)
                    && let Ok(v) = PhysicsVelocity::new(linear, angular)
                {
                    e.insert(v);
                }
            }
            Op::Despawn(i) => {
                if let Some(entity) = self.pick(*i) {
                    self.world.despawn(entity);
                }
            }
            Op::SetBody(i, b) => {
                if let Some(b) = body(b) {
                    self.insert(*i, b);
                }
            }
            Op::RemoveBody(i) => self.remove::<PhysicsBody>(*i),
            Op::SetCollider(i, c) => {
                if let Some(c) = collider(c) {
                    self.insert(*i, c);
                }
            }
            Op::RemoveCollider(i) => self.remove::<PhysicsCollider>(*i),
            Op::SetVelocity(i, v) => {
                let (linear, angular) = pair(v);
                if let Ok(v) = PhysicsVelocity::new(linear, angular) {
                    self.insert(*i, v);
                }
            }
            Op::RemoveVelocity(i) => self.remove::<PhysicsVelocity>(*i),
            Op::SetForce(i, v) => {
                let (force, torque) = pair(v);
                if let Ok(v) = PhysicsExternalForce::new(force, torque) {
                    self.insert(*i, v);
                }
            }
            Op::RemoveForce(i) => self.remove::<PhysicsExternalForce>(*i),
            Op::Impulse(i, v) => {
                let (linear, angular) = pair(v);
                if let Ok(v) = PhysicsExternalImpulse::new(linear, angular) {
                    self.insert(*i, v);
                }
            }
            Op::Teleport(i, at, rotation) => {
                let Some(entity) = self.pick(*i) else {
                    return;
                };
                let translation = Vec3::from_array(vec3(at));
                let rotation = Quat::from_array(rotation.map(F::get));
                let bad = !translation.is_finite()
                    || !rotation.is_finite()
                    || translation.abs().max_element() > MAX_POSITION;
                if let Some(mut transform) = self.world.get_mut::<Transform>(entity) {
                    transform.translation = translation;
                    transform.rotation = rotation;
                }
                if bad {
                    self.tainted.insert(entity);
                } else {
                    self.tainted.remove(&entity);
                }
            }
            Op::Tick(n) => {
                for _ in 0..=(n % 4) {
                    if self.ticks >= MAX_TICKS {
                        return;
                    }
                    self.ticks += 1;
                    test_support::step(&mut self.world);
                    self.check();
                }
            }
            Op::Settings(rate, gravity) => {
                // anything at all: the sync checks it
                let settings = PhysicsSettings {
                    tick_rate: u32::from(*rate),
                    gravity: vec3(gravity),
                };
                // what `sync_clocks` does in the app
                let timestep = settings.timestep();
                self.world
                    .resource_mut::<Time<Fixed>>()
                    .set_timestep(timestep);
                *self.world.resource_mut::<PhysicsSettings>() = settings;
            }
            Op::Query(q) => self.query(q),
            Op::Pile {
                count,
                at,
                collider: c,
            } => {
                let Some(c) = collider(c) else {
                    return;
                };
                for _ in 0..count % MAX_PILE {
                    let Some(entity) = self.spawn(vec3(at)) else {
                        return;
                    };
                    self.world
                        .entity_mut(entity)
                        .insert((PhysicsBody::dynamic(), c));
                }
            }
        }
    }

    fn query(&self, q: &Query) {
        let exclude = (q.flags & 16 != 0).then(|| self.pick(q.exclude)).flatten();
        let filter = QueryFilterSpec {
            groups: CollisionGroups::default(),
            sensors: q.flags & 8 != 0,
            exclude,
        };
        let mut budget = QueryBudget::new(u32::from(q.budget) * 100);
        let physics = self.world.resource::<PhysicsWorld>();
        let hits: Vec<QueryHit> = match q.flags & 3 {
            0 | 1 => {
                let Ok(ray) = RayRequest::new(
                    vec3(&q.origin),
                    vec3(&q.direction),
                    q.distance.get(),
                    q.flags & 4 != 0,
                    filter,
                ) else {
                    return;
                };
                if q.flags.trailing_zeros() >= 2 {
                    physics
                        .raycast_within(&ray, &mut budget)
                        .unwrap_or_default()
                        .into_iter()
                        .collect()
                } else {
                    physics
                        .raycast_all_within(&ray, &mut budget)
                        .unwrap_or_default()
                }
            }
            kind => {
                let Ok(shape) = QueryShape::new(
                    shape(q.flags >> 5, &q.size),
                    vec3(&q.origin),
                    [0.0, 0.0, 0.0, 1.0],
                ) else {
                    return;
                };
                if kind == 2 {
                    let Ok(cast) =
                        ShapeCastRequest::new(shape, vec3(&q.direction), q.distance.get(), filter)
                    else {
                        return;
                    };
                    physics
                        .shapecast_within(&cast, &mut budget)
                        .unwrap_or_default()
                        .into_iter()
                        .collect()
                } else {
                    physics
                        .overlap_within(&OverlapRequest::new(shape, filter), &mut budget)
                        .unwrap_or_default()
                }
            }
        };
        for hit in hits {
            let finite = hit
                .point
                .iter()
                .chain(&hit.normal)
                .chain([&hit.distance])
                .all(|v| v.is_finite());
            assert!(finite, "a query hit isn't finite: {hit:?}");
        }
    }

    /// the checks after every tick, see the module docs
    fn check(&mut self) {
        test_support::assert_consistent(&mut self.world);
        let physics = self.world.resource::<PhysicsWorld>();
        let rapier = physics.rapier();
        for (_, rb) in rapier.bodies.iter() {
            let t = rb.translation();
            assert!(
                t.is_finite() && rb.rotation().is_finite(),
                "a rapier body's pose isn't finite: {t:?}"
            );
            assert!(
                t.abs().max_element() <= MAX_POSITION,
                "a rapier body is out of bounds: {t:?}"
            );
            assert!(
                rb.linvel().is_finite() && rb.angvel().is_finite(),
                "a rapier body's velocity isn't finite"
            );
        }
        let events = physics.contact_events();
        assert!(events.len() <= MAX_CONTACT_EVENTS_PER_TICK as usize);
        for event in events {
            if let Some(contact) = event.contact {
                let finite = contact
                    .point
                    .iter()
                    .chain(&contact.normal)
                    .all(|v| v.is_finite());
                assert!(finite, "a contact point isn't finite: {event:?}");
                assert!(
                    contact.point.iter().all(|v| v.abs() <= MAX_POSITION),
                    "a contact point is out of bounds: {event:?}"
                );
            }
        }
        // a collider rapier kept may pair with every collider smaller than
        // it, but with at most the cap of ones its size or larger, and the
        // crowd check removed any that would have more
        let radius = |handle| {
            rapier
                .colliders
                .get(handle)
                .map_or(0.0, |c| c.shape().compute_local_bounding_sphere().radius)
        };
        for (handle, _) in rapier.colliders.iter() {
            let r = radius(handle);
            let bigger = rapier
                .narrow_phase
                .contact_pairs_with(handle)
                .filter(|pair| {
                    let other = if pair.collider1 == handle {
                        pair.collider2
                    } else {
                        pair.collider1
                    };
                    radius(other) >= r
                })
                .count();
            // the broad phase pairs within a skin the crowd check doesn't
            // grow boxes by, so allow the next ring of neighbours
            assert!(
                bigger <= MAX_COLLIDER_PAIRS as usize * 4,
                "a collider rapier kept has {bigger} pairs with colliders its size or larger"
            );
        }

        let tainted = &self.tainted;
        let mut transforms = self
            .world
            .query_filtered::<(Entity, &Transform), With<PhysicsBody>>();
        for (entity, transform) in transforms.iter(&self.world) {
            if tainted.contains(&entity) {
                continue;
            }
            assert!(
                transform.translation.is_finite() && transform.rotation.is_finite(),
                "{entity}'s Transform isn't finite: {transform:?}"
            );
        }
        let mut velocities = self.world.query::<(Entity, &PhysicsVelocity)>();
        for (entity, v) in velocities.iter(&self.world) {
            let finite = v.linear().iter().chain(&v.angular()).all(|x| x.is_finite());
            assert!(finite, "{entity}'s velocity isn't finite: {v:?}");
        }
    }
}

/// runs `bytes` as a case: see the module docs
pub fn run(bytes: &[u8]) {
    run_ops(&decode(bytes));
}

/// runs `ops` as a case, then ticks once more so every op is stepped
pub fn run_ops(ops: &[Op]) {
    let mut case = Case::new();
    for op in ops {
        case.apply(op);
    }
    case.apply(&Op::Tick(0));
}

/// the `physics_cubes1` scene
///
/// the module's fixed ground, a 3 x 3 x 4 stack of cubes, the hopper (which
/// reports contacts) and the sensor zone, the kinematic platform and the cube
/// riding it, and the neighbor's row of cubes
///
/// then a second of ticks with the hopper's two kinds of hop and the raycasts
/// the module makes.
///
/// the seed both fuzz corpora start from
#[must_use]
pub fn physics_cubes1() -> Vec<Op> {
    let s = F::small;
    let unit = Collider {
        flags: 0,
        size: [s(0.5); 3],
        density: s(1.0),
        friction: s(0.5),
        restitution: s(0.0),
    };
    let dynamic = Body {
        flags: 0,
        gravity_scale: s(1.0),
        damping: [s(0.0); 2],
    };
    let cube = |at: [f32; 3]| Op::Spawn {
        at: at.map(s),
        body: Some(dynamic),
        collider: Some(unit),
        velocity: Some([s(0.0); 6]),
    };
    let mut ops = vec![Op::Spawn {
        at: [s(0.0), s(-0.5), s(0.0)],
        body: None,
        collider: Some(Collider {
            size: [s(15.0), s(0.5), s(15.0)],
            ..unit
        }),
        velocity: None,
    }];
    for layer in 0..4 {
        for row in 0..3 {
            for column in 0..3 {
                ops.push(cube([
                    column as f32 - 1.0,
                    (layer as f32).mul_add(1.0, 0.5),
                    row as f32 - 1.0,
                ]));
            }
        }
    }
    // the hopper, reporting contacts
    ops.push(Op::Spawn {
        at: [s(-6.0), s(0.5), s(0.0)],
        body: Some(dynamic),
        collider: Some(Collider { flags: 8, ..unit }),
        velocity: Some([s(0.0); 6]),
    });
    // the sensor zone, reporting too
    ops.push(Op::Spawn {
        at: [s(-3.0), s(1.0), s(0.0)],
        body: None,
        collider: Some(Collider {
            flags: 4 | 8,
            size: [s(1.0), s(1.0), s(1.5)],
            ..unit
        }),
        velocity: None,
    });
    // the platform, and the cube riding it
    ops.push(Op::Spawn {
        at: [s(7.0), s(1.0), s(0.0)],
        body: Some(Body {
            flags: 2,
            ..dynamic
        }),
        collider: Some(Collider {
            size: [s(1.5), s(0.25), s(1.5)],
            ..unit
        }),
        velocity: None,
    });
    ops.push(cube([7.0, 1.75, 0.0]));
    // the neighbor's row
    for i in 0..5 {
        ops.push(cube([(i as f32).mul_add(2.0, -4.0), 0.5, -4.0]));
    }
    let hopper = 37;
    let down = |x: f32, z: f32| {
        Op::Query(Query {
            flags: 1 | 4 | 8,
            origin: [s(x), s(20.0), s(z)],
            direction: [s(0.0), s(-1.0), s(0.0)],
            distance: s(30.0),
            size: [s(0.0); 3],
            exclude: 0,
            budget: 100,
        })
    };
    for second in 0..4 {
        ops.push(Op::Tick(3));
        ops.push(down(0.0, 0.0));
        ops.push(down(0.0, -4.0));
        // a hop at the stack, then at the row
        let hop = if second % 2 == 0 {
            [s(4.0), s(5.0), s(0.0)]
        } else {
            [s(0.0), s(5.0), s(-4.0)]
        };
        ops.push(Op::Impulse(
            hopper,
            [hop[0], hop[1], hop[2], s(0.0), s(0.0), s(0.0)],
        ));
        // the platform swings
        ops.push(Op::Teleport(
            39,
            [s((second as f32).mul_add(0.5, 7.0)), s(1.0), s(0.0)],
            [s(0.0), s(0.0), s(0.0), s(1.0)],
        ));
        for _ in 0..4 {
            ops.push(Op::Tick(3));
        }
    }
    ops
}
