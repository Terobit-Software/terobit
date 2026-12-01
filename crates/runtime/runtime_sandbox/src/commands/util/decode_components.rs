//! Decodes and checks the component list a guest attaches to a `SPAWN` or
//! `INSERT` payload, and the id list of a `REMOVE` payload (see
//! `terobit_v1_abi::commands`), without touching the world. The results are
//! inserted or removed once the whole buffer has been checked.
//!
//! DIRECT queries (see [`crate::direct`]) use the same checks for `set`
//! ([`decode_component`], then [`Decoded::write`]) and the matching
//! [`ComponentKind::encode`] for `get`.
//!
//! The list is a flat run of records, each laid out as:
//!
//! | bytes          | field                     |
//! |----------------|---------------------------|
//! | `u32` (LE)     | component id              |
//! | `u32` (LE)     | component data length     |
//! | `[u8; length]` | component data            |

use bevy::{
    camera::{Camera, Camera3d, PerspectiveProjection, Projection},
    color::Color,
    ecs::{
        component::ComponentId,
        world::{EntityRef, EntityWorldMut, World},
    },
    light::DirectionalLight,
    math::{Quat, Vec3, Vec4},
    mesh::Mesh3d,
    pbr::{MeshMaterial3d, StandardMaterial},
    transform::components::Transform,
};
use runtime_physics::{
    BodyKind, ColliderShape, CollisionGroups, LockedAxes, PhysicsBody, PhysicsCollider,
    PhysicsExternalForce, PhysicsExternalImpulse, PhysicsValueError, PhysicsVelocity,
};
use snafu::{OptionExt, ResultExt, Snafu, ensure};
use terobit_v1_abi::ecs::components::{
    body::{
        self, BODY_KIND_DYNAMIC, BODY_KIND_FIXED, BODY_KIND_KINEMATIC_POSITION,
        BODY_KIND_KINEMATIC_VELOCITY, LOCK_ALL, LOCK_ROTATION_X, LOCK_ROTATION_Y, LOCK_ROTATION_Z,
        LOCK_TRANSLATION_X, LOCK_TRANSLATION_Y, LOCK_TRANSLATION_Z, RIGID_BODY_COMPONENT_ID,
    },
    camera::{self, CAMERA_COMPONENT_ID},
    collider::{
        self, COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_CAPSULE, COLLIDER_SHAPE_CUBOID,
        COLLIDER_SHAPE_CYLINDER, COLLIDER_SHAPE_SPHERE,
    },
    color::{self, COLOR_COMPONENT_ID},
    force::{self, EXTERNAL_FORCE_COMPONENT_ID, EXTERNAL_IMPULSE_COMPONENT_ID},
    light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
    mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_PLANE, MESH_SHAPE_SPHERE},
    transform::{self, TRANSFORM_COMPONENT_ID},
    velocity::{self, VELOCITY_COMPONENT_ID},
};

use crate::render::{MeshShape, ModuleColor, ModuleMesh};

/// Size of a component record header (id + data length).
const RECORD_HEADER_LEN: usize = 8;

// the SDK clamps to the ABI's copy of the physics limits, so a value it
// builds is never one the host's rejects
mod same_limits {
    use runtime_consts::physics as host;
    use terobit_v1_abi::ecs::components::{body, collider, force, velocity};

    const _: () = assert!(body::MAX_GRAVITY_SCALE == host::MAX_GRAVITY_SCALE);
    const _: () = assert!(body::MAX_DAMPING == host::MAX_DAMPING);
    const _: () = assert!(collider::MIN_SHAPE_SIZE == host::MIN_SHAPE_SIZE);
    const _: () = assert!(collider::MAX_SHAPE_SIZE == host::MAX_SHAPE_SIZE);
    const _: () = assert!(collider::MIN_DENSITY == host::MIN_DENSITY);
    const _: () = assert!(collider::MAX_DENSITY == host::MAX_DENSITY);
    const _: () = assert!(collider::DEFAULT_DENSITY == host::DEFAULT_DENSITY);
    const _: () = assert!(collider::MAX_FRICTION == host::MAX_FRICTION);
    const _: () = assert!(collider::DEFAULT_FRICTION == host::DEFAULT_FRICTION);
    const _: () = assert!(collider::MAX_RESTITUTION == host::MAX_RESTITUTION);
    const _: () = assert!(velocity::MAX_LINEAR_SPEED == host::MAX_LINEAR_SPEED);
    const _: () = assert!(velocity::MAX_ANGULAR_SPEED == host::MAX_ANGULAR_SPEED);
    const _: () = assert!(force::MAX_FORCE == host::MAX_FORCE);
    const _: () = assert!(force::MAX_IMPULSE == host::MAX_IMPULSE);
    const _: () = assert!(terobit_v1_abi::ecs::physics::MAX_QUERY_HITS == host::MAX_QUERY_HITS);
    const _: () = assert!(
        terobit_v1_abi::ecs::physics::MAX_PHYSICS_QUERIES_PER_STAGE
            == host::MAX_PHYSICS_QUERIES_PER_STAGE
    );
    const _: () = assert!(terobit_v1_abi::ecs::physics::MAX_RAY_LENGTH == host::MAX_RAY_LENGTH);
}

#[derive(Debug, Snafu)]
pub enum DecodeComponentsError {
    /// malformed component record at byte `offset`
    #[snafu(display("malformed component record at byte {offset}"))]
    Malformed {
        /// offset in bytes
        offset: usize,
    },

    /// component `id` expected `expected` bytes, got `got`
    #[snafu(display("component {id} expected {expected} bytes, got {got}"))]
    WrongSize {
        /// the id involved
        id: u32,
        /// what was expected
        expected: usize,
        /// what was given
        got: usize,
    },

    /// component `id` has non-finite or degenerate transform values
    #[snafu(display("component {id} has non-finite or degenerate transform values"))]
    InvalidTransform {
        /// the id involved
        id: u32,
    },

    /// component `id` has unknown mesh shape `shape`
    #[snafu(display("component {id} has unknown mesh shape {shape}"))]
    UnknownMeshShape {
        /// the id involved
        id: u32,
        /// the shape involved
        shape: u32,
    },

    /// component `id` (`name`) has out of range values
    #[snafu(display("component {id} ({name}) has out of range values"))]
    OutOfRange {
        /// the id involved
        id: u32,
        /// the name involved
        name: &'static str,
    },

    /// unknown component id `id`
    #[snafu(display("unknown component id {id}"))]
    UnknownComponent {
        /// the id involved
        id: u32,
    },

    /// component id list is `len` bytes, not a whole number of 4 byte ids
    #[snafu(display("component id list is {len} bytes, not a whole number of 4 byte ids"))]
    MalformedIds {
        /// length in bytes
        len: usize,
    },

    /// component `id` has unknown `field` `value`
    #[snafu(display("component {id} has unknown {field} {value}"))]
    UnknownTag {
        /// the id involved
        id: u32,
        /// the field involved
        field: &'static str,
        /// the rejected value
        value: u32,
    },

    /// component `id` has `field` `value`, which sets bits it may not
    #[snafu(display("component {id} has {field} {value:#x}, which sets bits it may not"))]
    BadBits {
        /// the id involved
        id: u32,
        /// the field involved
        field: &'static str,
        /// the rejected value
        value: u32,
    },

    /// component `id` has size[`index`] set, which its shape doesn't use
    #[snafu(display("component {id} has size[{index}] set, which its shape doesn't use"))]
    UnusedSize {
        /// the id involved
        id: u32,
        /// the index involved
        index: usize,
    },

    /// component `id` has a physics value that isn't allowed
    #[snafu(display("component {id} has a physics value that isn't allowed"))]
    Physics {
        /// the id involved
        id: u32,
        /// the error underneath
        source: PhysicsValueError,
    },
}

/// One component decoded and checked, ready to insert. Holds no assets, so
/// decoding never touches the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decoded {
    Transform(Transform),
    Mesh(MeshShape),
    Color([f32; 4]),
    Camera {
        fov_y: f32,
        near: f32,
        far: f32,
    },
    DirectionalLight {
        color: [f32; 3],
        illuminance: f32,
        shadows: bool,
    },
    RigidBody(PhysicsBody),
    Collider(PhysicsCollider),
    Velocity(PhysicsVelocity),
    ExternalForce(PhysicsExternalForce),
    ExternalImpulse(PhysicsExternalImpulse),
}

/// Writes `value` over the entity's `T` only if they differ, so an unchanged
/// write is no change: physics doesn't wake a body, re-apply its force or
/// copy it to mirrors again for it. `false` if the entity has no `T`.
fn write_physics<
    T: bevy::ecs::component::Component<Mutability = bevy::ecs::component::Mutable> + PartialEq,
>(
    entity: &mut EntityWorldMut,
    value: T,
) -> bool {
    use bevy::ecs::change_detection::DetectChangesMut;
    entity.get_mut::<T>().is_some_and(|mut current| {
        current.set_if_neq(value);
        true
    })
}

impl Decoded {
    /// Overwrites the component the entity already has through Bevy's `Mut`,
    /// so its change tick is stamped. Returns `false`, changing nothing, if
    /// the entity doesn't have it. Fields the ABI doesn't carry (a camera's
    /// aspect ratio, a light's shadow settings) are kept.
    pub fn write(self, entity: &mut EntityWorldMut) -> bool {
        match self {
            Self::Transform(t) => match entity.get_mut::<Transform>() {
                Some(mut current) => *current = t,
                None => return false,
            },
            Self::Mesh(shape) => match entity.get_mut::<ModuleMesh>() {
                Some(mut current) => current.0 = shape,
                None => return false,
            },
            Self::Color(rgba) => match entity.get_mut::<ModuleColor>() {
                Some(mut current) => current.0 = rgba,
                None => return false,
            },
            Self::Camera { fov_y, near, far } => {
                if !entity.contains::<Camera3d>() {
                    return false;
                }
                let Some(mut projection) = entity.get_mut::<Projection>() else {
                    return false;
                };
                let Projection::Perspective(p) = &mut *projection else {
                    return false;
                };
                p.fov = fov_y;
                p.near = near;
                p.far = far;
            }
            Self::DirectionalLight {
                color: [r, g, b],
                illuminance,
                shadows,
            } => match entity.get_mut::<DirectionalLight>() {
                Some(mut l) => {
                    l.color = Color::srgb(r, g, b);
                    l.illuminance = illuminance;
                    l.shadow_maps_enabled = shadows;
                }
                None => return false,
            },
            Self::RigidBody(body) => return write_physics(entity, body),
            Self::Collider(collider) => return write_physics(entity, collider),
            Self::Velocity(velocity) => return write_physics(entity, velocity),
            Self::ExternalForce(force) => return write_physics(entity, force),
            Self::ExternalImpulse(impulse) => return write_physics(entity, impulse),
        }
        true
    }

    /// Inserts the component, replacing one the entity already has.
    pub fn insert(self, entity: &mut EntityWorldMut) {
        match self {
            Self::Transform(t) => {
                entity.insert(t);
            }
            Self::Mesh(shape) => {
                entity.insert(ModuleMesh(shape));
            }
            Self::Color(rgba) => {
                entity.insert(ModuleColor(rgba));
            }
            Self::Camera { fov_y, near, far } => {
                entity.insert((
                    Camera3d::default(),
                    Projection::Perspective(PerspectiveProjection {
                        fov: fov_y,
                        near,
                        far,
                        ..PerspectiveProjection::default()
                    }),
                ));
            }
            Self::DirectionalLight {
                color: [r, g, b],
                illuminance,
                shadows,
            } => {
                entity.insert(DirectionalLight {
                    color: Color::srgb(r, g, b),
                    illuminance,
                    shadow_maps_enabled: shadows,
                    ..DirectionalLight::default()
                });
            }
            // each requires a `Transform`, so an entity without one gets an
            // identity one
            Self::RigidBody(body) => {
                entity.insert(body);
            }
            Self::Collider(collider) => {
                entity.insert(collider);
            }
            Self::Velocity(velocity) => {
                entity.insert(velocity);
            }
            Self::ExternalForce(force) => {
                entity.insert(force);
            }
            Self::ExternalImpulse(impulse) => {
                entity.insert(impulse);
            }
        }
    }
}

/// A component id the HOST knows, as named by a `REMOVE` or a query. Add new
/// components here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Transform,
    Mesh,
    Color,
    Camera,
    DirectionalLight,
    RigidBody,
    Collider,
    Velocity,
    ExternalForce,
    ExternalImpulse,
}

impl ComponentKind {
    pub fn from_id(id: u32) -> Result<Self, DecodeComponentsError> {
        Ok(match id {
            TRANSFORM_COMPONENT_ID => Self::Transform,
            MESH_COMPONENT_ID => Self::Mesh,
            COLOR_COMPONENT_ID => Self::Color,
            CAMERA_COMPONENT_ID => Self::Camera,
            DIRECTIONAL_LIGHT_COMPONENT_ID => Self::DirectionalLight,
            RIGID_BODY_COMPONENT_ID => Self::RigidBody,
            COLLIDER_COMPONENT_ID => Self::Collider,
            VELOCITY_COMPONENT_ID => Self::Velocity,
            EXTERNAL_FORCE_COMPONENT_ID => Self::ExternalForce,
            EXTERNAL_IMPULSE_COMPONENT_ID => Self::ExternalImpulse,
            id => return UnknownComponentSnafu { id }.fail(),
        })
    }

    /// Removes the component, if the entity has it.
    pub fn remove(self, entity: &mut EntityWorldMut) {
        match self {
            Self::Transform => {
                entity.remove::<Transform>();
            }
            Self::Mesh => {
                entity.remove::<(ModuleMesh, Mesh3d, MeshMaterial3d<StandardMaterial>)>();
            }
            Self::Color => {
                entity.remove::<ModuleColor>();
            }
            Self::Camera => {
                entity.remove::<(Camera3d, Camera, Projection)>();
            }
            Self::DirectionalLight => {
                entity.remove::<DirectionalLight>();
            }
            Self::RigidBody => {
                entity.remove::<PhysicsBody>();
            }
            Self::Collider => {
                entity.remove::<PhysicsCollider>();
            }
            Self::Velocity => {
                entity.remove::<PhysicsVelocity>();
            }
            Self::ExternalForce => {
                entity.remove::<PhysicsExternalForce>();
            }
            Self::ExternalImpulse => {
                entity.remove::<PhysicsExternalImpulse>();
            }
        }
    }

    /// The ABI id of this component.
    pub const fn id(self) -> u32 {
        match self {
            Self::Transform => TRANSFORM_COMPONENT_ID,
            Self::Mesh => MESH_COMPONENT_ID,
            Self::Color => COLOR_COMPONENT_ID,
            Self::Camera => CAMERA_COMPONENT_ID,
            Self::DirectionalLight => DIRECTIONAL_LIGHT_COMPONENT_ID,
            Self::RigidBody => RIGID_BODY_COMPONENT_ID,
            Self::Collider => COLLIDER_COMPONENT_ID,
            Self::Velocity => VELOCITY_COMPONENT_ID,
            Self::ExternalForce => EXTERNAL_FORCE_COMPONENT_ID,
            Self::ExternalImpulse => EXTERNAL_IMPULSE_COMPONENT_ID,
        }
    }

    /// Byte length of the component's ABI layout.
    pub const fn size(self) -> usize {
        match self {
            Self::Transform => size_of::<transform::Transform>(),
            Self::Mesh => size_of::<mesh::Mesh>(),
            Self::Color => size_of::<color::Color>(),
            Self::Camera => size_of::<camera::Camera>(),
            Self::DirectionalLight => size_of::<light::DirectionalLight>(),
            Self::RigidBody => size_of::<body::RigidBody>(),
            Self::Collider => size_of::<collider::Collider>(),
            Self::Velocity => size_of::<velocity::Velocity>(),
            Self::ExternalForce => size_of::<force::ExternalForce>(),
            Self::ExternalImpulse => size_of::<force::ExternalImpulse>(),
        }
    }

    /// The Bevy components an entity needs for this kind to be on it, by
    /// id; `None` for one the world has never registered. A camera also
    /// needs a perspective projection, which only [`is_on`](Self::is_on)
    /// checks.
    pub fn bevy_components(self, world: &World) -> Vec<Option<ComponentId>> {
        match self {
            Self::Transform => vec![world.component_id::<Transform>()],
            Self::Mesh => vec![world.component_id::<ModuleMesh>()],
            Self::Color => vec![world.component_id::<ModuleColor>()],
            Self::Camera => vec![
                world.component_id::<Camera3d>(),
                world.component_id::<Projection>(),
            ],
            Self::DirectionalLight => vec![world.component_id::<DirectionalLight>()],
            Self::RigidBody => vec![world.component_id::<PhysicsBody>()],
            Self::Collider => vec![world.component_id::<PhysicsCollider>()],
            Self::Velocity => vec![world.component_id::<PhysicsVelocity>()],
            Self::ExternalForce => vec![world.component_id::<PhysicsExternalForce>()],
            Self::ExternalImpulse => {
                vec![world.component_id::<PhysicsExternalImpulse>()]
            }
        }
    }

    /// Whether `entity` has the component, as a query term sees it.
    pub fn is_on(self, entity: EntityRef) -> bool {
        match self {
            Self::Transform => entity.contains::<Transform>(),
            Self::Mesh => entity.contains::<ModuleMesh>(),
            Self::Color => entity.contains::<ModuleColor>(),
            Self::Camera => {
                entity.contains::<Camera3d>()
                    && matches!(entity.get::<Projection>(), Some(Projection::Perspective(_)))
            }
            Self::DirectionalLight => entity.contains::<DirectionalLight>(),
            Self::RigidBody => entity.contains::<PhysicsBody>(),
            Self::Collider => entity.contains::<PhysicsCollider>(),
            Self::Velocity => entity.contains::<PhysicsVelocity>(),
            Self::ExternalForce => entity.contains::<PhysicsExternalForce>(),
            Self::ExternalImpulse => entity.contains::<PhysicsExternalImpulse>(),
        }
    }

    /// Appends the component's ABI bytes to `out`, or returns `false` if the
    /// entity doesn't have it. Never marks the component changed.
    pub fn encode(self, entity: EntityRef, out: &mut Vec<u8>) -> bool {
        match self {
            Self::Transform => match entity.get::<Transform>() {
                Some(t) => push(out, encode_transform(t)),
                None => return false,
            },
            Self::Mesh => match entity.get::<ModuleMesh>() {
                Some(m) => push(out, encode_mesh(m)),
                None => return false,
            },
            Self::Color => match entity.get::<ModuleColor>() {
                Some(c) => push(out, encode_color(c)),
                None => return false,
            },
            Self::Camera => {
                let camera = entity
                    .contains::<Camera3d>()
                    .then(|| entity.get::<Projection>().and_then(encode_camera))
                    .flatten();
                match camera {
                    Some(c) => push(out, c),
                    None => return false,
                }
            }
            Self::DirectionalLight => match entity.get::<DirectionalLight>() {
                Some(l) => push(out, encode_light(l)),
                None => return false,
            },
            Self::RigidBody => match entity.get::<PhysicsBody>() {
                Some(b) => push(out, encode_body(b)),
                None => return false,
            },
            Self::Collider => match entity.get::<PhysicsCollider>() {
                Some(c) => push(out, encode_collider(c)),
                None => return false,
            },
            Self::Velocity => match entity.get::<PhysicsVelocity>() {
                Some(v) => push(out, encode_velocity(v)),
                None => return false,
            },
            Self::ExternalForce => match entity.get::<PhysicsExternalForce>() {
                Some(f) => push(out, encode_force(f)),
                None => return false,
            },
            Self::ExternalImpulse => match entity.get::<PhysicsExternalImpulse>() {
                Some(i) => push(out, encode_impulse(i)),
                None => return false,
            },
        }
        true
    }
}

/// A `Transform` in the ABI layout.
pub const fn encode_transform(t: &Transform) -> transform::Transform {
    transform::Transform {
        translation: t.translation.to_array(),
        rotation: t.rotation.to_array(),
        scale: t.scale.to_array(),
    }
}

/// A mesh in the ABI layout; sizes the shape doesn't use are 0.
pub const fn encode_mesh(m: &ModuleMesh) -> mesh::Mesh {
    let (shape, size) = match m.0 {
        MeshShape::Cuboid(size) => (MESH_SHAPE_CUBOID, size.to_array()),
        MeshShape::Sphere { radius } => (MESH_SHAPE_SPHERE, [radius, 0.0, 0.0]),
        MeshShape::Plane { width, depth } => (MESH_SHAPE_PLANE, [width, 0.0, depth]),
    };
    mesh::Mesh { shape, size }
}

/// A color in the ABI layout.
pub const fn encode_color(c: &ModuleColor) -> color::Color {
    color::Color { rgba: c.0 }
}

/// A camera in the ABI layout, if its projection is a perspective one.
pub const fn encode_camera(p: &Projection) -> Option<camera::Camera> {
    match p {
        Projection::Perspective(p) => Some(camera::Camera {
            fov_y: p.fov,
            near: p.near,
            far: p.far,
        }),
        _ => None,
    }
}

/// A directional light in the ABI layout.
pub fn encode_light(l: &DirectionalLight) -> light::DirectionalLight {
    let c = l.color.to_srgba();
    light::DirectionalLight {
        color: [c.red, c.green, c.blue],
        illuminance: l.illuminance,
        shadows: u32::from(l.shadow_maps_enabled),
    }
}

/// `(ABI bit, translation or rotation, axis)` for each locked axis.
const LOCK_BITS: [(u32, bool, usize); 6] = [
    (LOCK_TRANSLATION_X, true, 0),
    (LOCK_TRANSLATION_Y, true, 1),
    (LOCK_TRANSLATION_Z, true, 2),
    (LOCK_ROTATION_X, false, 0),
    (LOCK_ROTATION_Y, false, 1),
    (LOCK_ROTATION_Z, false, 2),
];

/// A rigid body in the ABI layout.
pub fn encode_body(b: &PhysicsBody) -> body::RigidBody {
    let kind = match b.kind() {
        BodyKind::Dynamic => BODY_KIND_DYNAMIC,
        BodyKind::Fixed => BODY_KIND_FIXED,
        BodyKind::KinematicPosition => BODY_KIND_KINEMATIC_POSITION,
        BodyKind::KinematicVelocity => BODY_KIND_KINEMATIC_VELOCITY,
    };
    let locks = b.locked_axes();
    let locked_axes = LOCK_BITS
        .iter()
        .filter(|(_, translation, axis)| {
            let axes = if *translation {
                &locks.translation
            } else {
                &locks.rotation
            };
            axes.get(*axis).copied().unwrap_or(false)
        })
        .fold(0, |bits, (bit, ..)| bits | bit);
    body::RigidBody {
        kind,
        gravity_scale: b.gravity_scale(),
        linear_damping: b.linear_damping(),
        angular_damping: b.angular_damping(),
        locked_axes,
        ccd: u32::from(b.ccd()),
        can_sleep: u32::from(b.can_sleep()),
    }
}

/// A collider in the ABI layout; size parts the shape doesn't use are 0.
pub fn encode_collider(c: &PhysicsCollider) -> collider::Collider {
    let (shape, size) = match c.shape() {
        ColliderShape::Cuboid { half_extents } => (COLLIDER_SHAPE_CUBOID, half_extents),
        ColliderShape::Sphere { radius } => (COLLIDER_SHAPE_SPHERE, [radius, 0.0, 0.0]),
        ColliderShape::Capsule {
            half_height,
            radius,
        } => (COLLIDER_SHAPE_CAPSULE, [half_height, radius, 0.0]),
        ColliderShape::Cylinder {
            half_height,
            radius,
        } => (COLLIDER_SHAPE_CYLINDER, [half_height, radius, 0.0]),
    };
    let groups = c.groups();
    collider::Collider {
        shape,
        size,
        density: c.density(),
        friction: c.friction(),
        restitution: c.restitution(),
        sensor: u32::from(c.sensor()),
        memberships: groups.memberships,
        filter: groups.filter,
        report_events: u32::from(c.report_events()),
    }
}

/// A velocity in the ABI layout.
pub const fn encode_velocity(v: &PhysicsVelocity) -> velocity::Velocity {
    velocity::Velocity {
        linear: v.linear(),
        angular: v.angular(),
    }
}

/// A force in the ABI layout.
pub const fn encode_force(f: &PhysicsExternalForce) -> force::ExternalForce {
    force::ExternalForce {
        force: f.force(),
        torque: f.torque(),
    }
}

/// An impulse in the ABI layout.
pub const fn encode_impulse(i: &PhysicsExternalImpulse) -> force::ExternalImpulse {
    force::ExternalImpulse {
        linear: i.linear(),
        angular: i.angular(),
    }
}

/// Decodes and checks every component in `payload`. Fails on the first
/// malformed, wrong sized, out of range or unknown component.
pub fn decode_components(mut payload: &[u8]) -> Result<Vec<Decoded>, DecodeComponentsError> {
    let total = payload.len();
    let mut out = Vec::new();

    while !payload.is_empty() {
        let offset = total - payload.len();

        let (header, rest) = payload
            .split_first_chunk::<RECORD_HEADER_LEN>()
            .context(MalformedSnafu { offset })?;
        let id = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;

        let (data, rest) = rest
            .split_at_checked(len)
            .context(MalformedSnafu { offset })?;

        out.push(decode_component(id, data)?);
        payload = rest;
    }

    Ok(out)
}

/// Decodes and checks one component. Add new components here.
pub fn decode_component(id: u32, data: &[u8]) -> Result<Decoded, DecodeComponentsError> {
    Ok(match id {
        TRANSFORM_COMPONENT_ID => {
            let t: transform::Transform = read(id, data)?;
            let translation = Vec3::from_array(t.translation);
            let scale = Vec3::from_array(t.scale);
            ensure!(
                translation.is_finite() && scale.is_finite(),
                InvalidTransformSnafu { id }
            );
            // a rotation that is already unit length (as the HOST hands
            // them out) is kept bit for bit, so writing back an unchanged
            // Transform is no change: physics would take a renormalized one
            // as a teleport
            let rotation = Vec4::from_array(t.rotation);
            let rotation = if rotation.is_finite() && rotation.is_normalized() {
                rotation
            } else {
                rotation
                    .try_normalize()
                    .context(InvalidTransformSnafu { id })?
            };
            Decoded::Transform(Transform {
                translation,
                rotation: Quat::from_vec4(rotation),
                scale,
            })
        }
        MESH_COMPONENT_ID => {
            let m: mesh::Mesh = read(id, data)?;
            Decoded::Mesh(mesh_shape(id, m)?)
        }
        COLOR_COMPONENT_ID => {
            let c: color::Color = read(id, data)?;
            ensure!(
                c.rgba.iter().all(|v| v.is_finite() && *v >= 0.0),
                OutOfRangeSnafu { id, name: "color" }
            );
            Decoded::Color(c.rgba)
        }
        CAMERA_COMPONENT_ID => {
            let c: camera::Camera = read(id, data)?;
            ensure!(
                c.fov_y.is_finite()
                    && c.fov_y > 0.0
                    && c.fov_y < core::f32::consts::PI
                    && c.near.is_finite()
                    && c.near > 0.0
                    && c.far.is_finite()
                    && c.far > c.near,
                OutOfRangeSnafu { id, name: "camera" }
            );
            Decoded::Camera {
                fov_y: c.fov_y,
                near: c.near,
                far: c.far,
            }
        }
        DIRECTIONAL_LIGHT_COMPONENT_ID => {
            let l: light::DirectionalLight = read(id, data)?;
            ensure!(
                l.color.iter().all(|v| v.is_finite() && *v >= 0.0)
                    && l.illuminance.is_finite()
                    && l.illuminance >= 0.0
                    && l.shadows <= 1,
                OutOfRangeSnafu {
                    id,
                    name: "directional light"
                }
            );
            Decoded::DirectionalLight {
                color: l.color,
                illuminance: l.illuminance,
                shadows: l.shadows == 1,
            }
        }
        RIGID_BODY_COMPONENT_ID => Decoded::RigidBody(decode_body(id, read(id, data)?)?),
        COLLIDER_COMPONENT_ID => Decoded::Collider(decode_collider(id, read(id, data)?)?),
        VELOCITY_COMPONENT_ID => {
            let v: velocity::Velocity = read(id, data)?;
            Decoded::Velocity(
                PhysicsVelocity::new(v.linear, v.angular).context(PhysicsSnafu { id })?,
            )
        }
        EXTERNAL_FORCE_COMPONENT_ID => {
            let f: force::ExternalForce = read(id, data)?;
            Decoded::ExternalForce(
                PhysicsExternalForce::new(f.force, f.torque).context(PhysicsSnafu { id })?,
            )
        }
        EXTERNAL_IMPULSE_COMPONENT_ID => {
            let i: force::ExternalImpulse = read(id, data)?;
            Decoded::ExternalImpulse(
                PhysicsExternalImpulse::new(i.linear, i.angular).context(PhysicsSnafu { id })?,
            )
        }
        id => return UnknownComponentSnafu { id }.fail(),
    })
}

/// A `u32` that must be 0 or 1.
fn flag(id: u32, field: &'static str, value: u32) -> Result<bool, DecodeComponentsError> {
    ensure!(value <= 1, BadBitsSnafu { id, field, value });
    Ok(value == 1)
}

/// Checks a rigid body through [`PhysicsBody`]'s constructors, the one set
/// of rules for host and module bodies.
fn decode_body(id: u32, b: body::RigidBody) -> Result<PhysicsBody, DecodeComponentsError> {
    let kind = match b.kind {
        BODY_KIND_DYNAMIC => BodyKind::Dynamic,
        BODY_KIND_FIXED => BodyKind::Fixed,
        BODY_KIND_KINEMATIC_POSITION => BodyKind::KinematicPosition,
        BODY_KIND_KINEMATIC_VELOCITY => BodyKind::KinematicVelocity,
        value => {
            return UnknownTagSnafu {
                id,
                field: "body kind",
                value,
            }
            .fail();
        }
    };
    ensure!(
        b.locked_axes & !LOCK_ALL == 0,
        BadBitsSnafu {
            id,
            field: "locked axes",
            value: b.locked_axes
        }
    );
    let mut locks = LockedAxes::default();
    for (bit, translation, axis) in LOCK_BITS {
        let locked = b.locked_axes & bit != 0;
        let axes = if translation {
            &mut locks.translation
        } else {
            &mut locks.rotation
        };
        if let Some(slot) = axes.get_mut(axis) {
            *slot = locked;
        }
    }
    let ccd = flag(id, "ccd", b.ccd)?;
    let can_sleep = flag(id, "can sleep", b.can_sleep)?;
    let body = PhysicsBody::new(kind)
        .with_gravity_scale(b.gravity_scale)
        .and_then(|body| body.with_damping(b.linear_damping, b.angular_damping))
        .context(PhysicsSnafu { id })?;
    Ok(body
        .with_locked_axes(locks)
        .with_ccd(ccd)
        .with_can_sleep(can_sleep))
}

/// Checks a collider through [`PhysicsCollider`]'s constructors. Size parts
/// the shape doesn't use must be exactly 0 (not -0), so one value has one
/// encoding.
fn decode_collider(
    id: u32,
    c: collider::Collider,
) -> Result<PhysicsCollider, DecodeComponentsError> {
    let [x, y, z] = c.size;
    let used = match c.shape {
        COLLIDER_SHAPE_CUBOID => 3,
        COLLIDER_SHAPE_SPHERE => 1,
        COLLIDER_SHAPE_CAPSULE | COLLIDER_SHAPE_CYLINDER => 2,
        value => {
            return UnknownTagSnafu {
                id,
                field: "collider shape",
                value,
            }
            .fail();
        }
    };
    for (index, part) in c.size.iter().enumerate().skip(used) {
        ensure!(part.to_bits() == 0, UnusedSizeSnafu { id, index });
    }
    let sensor = flag(id, "sensor", c.sensor)?;
    let report_events = flag(id, "report_events", c.report_events)?;
    let shape = match c.shape {
        COLLIDER_SHAPE_CUBOID => PhysicsCollider::cuboid(x, y, z),
        COLLIDER_SHAPE_SPHERE => PhysicsCollider::sphere(x),
        COLLIDER_SHAPE_CAPSULE => PhysicsCollider::capsule(x, y),
        _ => PhysicsCollider::cylinder(x, y),
    };
    let collider = shape
        .and_then(|s| s.with_density(c.density))
        .and_then(|s| s.with_friction(c.friction))
        .and_then(|s| s.with_restitution(c.restitution))
        .context(PhysicsSnafu { id })?;
    // every pair of masks is valid
    Ok(collider
        .with_sensor(sensor)
        .with_report_events(report_events)
        .with_groups(CollisionGroups {
            memberships: c.memberships,
            filter: c.filter,
        }))
}

/// Decodes a `REMOVE` payload's list of `u32` (LE) component ids. Fails if the
/// list is torn or names an unknown id.
pub fn decode_ids(payload: &[u8]) -> Result<Vec<ComponentKind>, DecodeComponentsError> {
    ensure!(
        payload.len().is_multiple_of(4),
        MalformedIdsSnafu { len: payload.len() }
    );
    payload
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| {
            ComponentKind::from_id(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        })
        .collect()
}

/// Checks a mesh component's shape and the sizes that shape uses.
fn mesh_shape(id: u32, m: mesh::Mesh) -> Result<MeshShape, DecodeComponentsError> {
    let positive = |v: f32| v.is_finite() && v > 0.0;
    let [x, y, z] = m.size;
    let shape = match m.shape {
        MESH_SHAPE_CUBOID if positive(x) && positive(y) && positive(z) => {
            MeshShape::Cuboid(Vec3::new(x, y, z))
        }
        MESH_SHAPE_SPHERE if positive(x) => MeshShape::Sphere { radius: x },
        MESH_SHAPE_PLANE if positive(x) && positive(z) => MeshShape::Plane { width: x, depth: z },
        MESH_SHAPE_CUBOID | MESH_SHAPE_SPHERE | MESH_SHAPE_PLANE => {
            return OutOfRangeSnafu { id, name: "mesh" }.fail();
        }
        shape => return UnknownMeshShapeSnafu { id, shape }.fail(),
    };
    Ok(shape)
}

/// Appends an ABI component's bytes to `out`.
fn push<T: bytemuck::Pod>(out: &mut Vec<u8>, value: T) {
    out.extend_from_slice(bytemuck::bytes_of(&value));
}

/// Reads an ABI component out of `data`, which must be exactly its size.
fn read<T: bytemuck::Pod>(id: u32, data: &[u8]) -> Result<T, DecodeComponentsError> {
    bytemuck::try_pod_read_unaligned(data)
        .ok()
        .context(WrongSizeSnafu {
            id,
            expected: size_of::<T>(),
            got: data.len(),
        })
}
