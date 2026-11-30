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
use snafu::{OptionExt, Snafu, ensure};
use terobit_v1_abi::ecs::components::{
    camera::{self, CAMERA_COMPONENT_ID},
    color::{self, COLOR_COMPONENT_ID},
    light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
    mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_PLANE, MESH_SHAPE_SPHERE},
    transform::{self, TRANSFORM_COMPONENT_ID},
};

use crate::render::{MeshShape, ModuleColor, ModuleMesh};

/// Size of a component record header (id + data length).
const RECORD_HEADER_LEN: usize = 8;

#[derive(Debug, Snafu)]
pub enum DecodeComponentsError {
    #[snafu(display("malformed component record at byte {offset}"))]
    Malformed { offset: usize },

    #[snafu(display("component {id} expected {expected} bytes, got {got}"))]
    WrongSize {
        id: u32,
        expected: usize,
        got: usize,
    },

    #[snafu(display("component {id} has non-finite or degenerate transform values"))]
    InvalidTransform { id: u32 },

    #[snafu(display("component {id} has unknown mesh shape {shape}"))]
    UnknownMeshShape { id: u32, shape: u32 },

    #[snafu(display("component {id} ({name}) has out of range values"))]
    OutOfRange { id: u32, name: &'static str },

    #[snafu(display("unknown component id {id}"))]
    UnknownComponent { id: u32 },

    #[snafu(display("component id list is {len} bytes, not a whole number of 4 byte ids"))]
    MalformedIds { len: usize },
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
}

impl Decoded {
    /// Overwrites the component the entity already has through Bevy's `Mut`,
    /// so its change tick is stamped. Returns `false`, changing nothing, if
    /// the entity doesn't have it. Fields the ABI doesn't carry (a camera's
    /// aspect ratio, a light's shadow settings) are kept.
    pub fn write(self, entity: &mut EntityWorldMut) -> bool {
        match self {
            Decoded::Transform(t) => match entity.get_mut::<Transform>() {
                Some(mut current) => *current = t,
                None => return false,
            },
            Decoded::Mesh(shape) => match entity.get_mut::<ModuleMesh>() {
                Some(mut current) => current.0 = shape,
                None => return false,
            },
            Decoded::Color(rgba) => match entity.get_mut::<ModuleColor>() {
                Some(mut current) => current.0 = rgba,
                None => return false,
            },
            Decoded::Camera { fov_y, near, far } => {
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
            Decoded::DirectionalLight {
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
        }
        true
    }

    /// Inserts the component, replacing one the entity already has.
    pub fn insert(self, entity: &mut EntityWorldMut) {
        match self {
            Decoded::Transform(t) => {
                entity.insert(t);
            }
            Decoded::Mesh(shape) => {
                entity.insert(ModuleMesh(shape));
            }
            Decoded::Color(rgba) => {
                entity.insert(ModuleColor(rgba));
            }
            Decoded::Camera { fov_y, near, far } => {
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
            Decoded::DirectionalLight {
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
}

impl ComponentKind {
    pub fn from_id(id: u32) -> Result<Self, DecodeComponentsError> {
        Ok(match id {
            TRANSFORM_COMPONENT_ID => ComponentKind::Transform,
            MESH_COMPONENT_ID => ComponentKind::Mesh,
            COLOR_COMPONENT_ID => ComponentKind::Color,
            CAMERA_COMPONENT_ID => ComponentKind::Camera,
            DIRECTIONAL_LIGHT_COMPONENT_ID => ComponentKind::DirectionalLight,
            id => return UnknownComponentSnafu { id }.fail(),
        })
    }

    /// Removes the component, if the entity has it.
    pub fn remove(self, entity: &mut EntityWorldMut) {
        match self {
            ComponentKind::Transform => {
                entity.remove::<Transform>();
            }
            ComponentKind::Mesh => {
                entity.remove::<(ModuleMesh, Mesh3d, MeshMaterial3d<StandardMaterial>)>();
            }
            ComponentKind::Color => {
                entity.remove::<ModuleColor>();
            }
            ComponentKind::Camera => {
                entity.remove::<(Camera3d, Camera, Projection)>();
            }
            ComponentKind::DirectionalLight => {
                entity.remove::<DirectionalLight>();
            }
        }
    }

    /// The ABI id of this component.
    pub fn id(self) -> u32 {
        match self {
            ComponentKind::Transform => TRANSFORM_COMPONENT_ID,
            ComponentKind::Mesh => MESH_COMPONENT_ID,
            ComponentKind::Color => COLOR_COMPONENT_ID,
            ComponentKind::Camera => CAMERA_COMPONENT_ID,
            ComponentKind::DirectionalLight => DIRECTIONAL_LIGHT_COMPONENT_ID,
        }
    }

    /// Byte length of the component's ABI layout.
    pub fn size(self) -> usize {
        match self {
            ComponentKind::Transform => size_of::<transform::Transform>(),
            ComponentKind::Mesh => size_of::<mesh::Mesh>(),
            ComponentKind::Color => size_of::<color::Color>(),
            ComponentKind::Camera => size_of::<camera::Camera>(),
            ComponentKind::DirectionalLight => size_of::<light::DirectionalLight>(),
        }
    }

    /// The Bevy components an entity needs for this kind to be on it, by
    /// id; `None` for one the world has never registered. A camera also
    /// needs a perspective projection, which only [`is_on`](Self::is_on)
    /// checks.
    pub fn bevy_components(self, world: &World) -> Vec<Option<ComponentId>> {
        match self {
            ComponentKind::Transform => vec![world.component_id::<Transform>()],
            ComponentKind::Mesh => vec![world.component_id::<ModuleMesh>()],
            ComponentKind::Color => vec![world.component_id::<ModuleColor>()],
            ComponentKind::Camera => vec![
                world.component_id::<Camera3d>(),
                world.component_id::<Projection>(),
            ],
            ComponentKind::DirectionalLight => vec![world.component_id::<DirectionalLight>()],
        }
    }

    /// Whether `entity` has the component, as a query term sees it.
    pub fn is_on(self, entity: EntityRef) -> bool {
        match self {
            ComponentKind::Transform => entity.contains::<Transform>(),
            ComponentKind::Mesh => entity.contains::<ModuleMesh>(),
            ComponentKind::Color => entity.contains::<ModuleColor>(),
            ComponentKind::Camera => {
                entity.contains::<Camera3d>()
                    && matches!(entity.get::<Projection>(), Some(Projection::Perspective(_)))
            }
            ComponentKind::DirectionalLight => entity.contains::<DirectionalLight>(),
        }
    }

    /// Appends the component's ABI bytes to `out`, or returns `false` if the
    /// entity doesn't have it. Never marks the component changed.
    pub fn encode(self, entity: EntityRef, out: &mut Vec<u8>) -> bool {
        match self {
            ComponentKind::Transform => match entity.get::<Transform>() {
                Some(t) => push(out, encode_transform(t)),
                None => return false,
            },
            ComponentKind::Mesh => match entity.get::<ModuleMesh>() {
                Some(m) => push(out, encode_mesh(m)),
                None => return false,
            },
            ComponentKind::Color => match entity.get::<ModuleColor>() {
                Some(c) => push(out, encode_color(c)),
                None => return false,
            },
            ComponentKind::Camera => {
                let camera = entity
                    .contains::<Camera3d>()
                    .then(|| entity.get::<Projection>().and_then(encode_camera))
                    .flatten();
                match camera {
                    Some(c) => push(out, c),
                    None => return false,
                }
            }
            ComponentKind::DirectionalLight => match entity.get::<DirectionalLight>() {
                Some(l) => push(out, encode_light(l)),
                None => return false,
            },
        }
        true
    }
}

/// A `Transform` in the ABI layout.
pub fn encode_transform(t: &Transform) -> transform::Transform {
    transform::Transform {
        translation: t.translation.to_array(),
        rotation: t.rotation.to_array(),
        scale: t.scale.to_array(),
    }
}

/// A mesh in the ABI layout; sizes the shape doesn't use are 0.
pub fn encode_mesh(m: &ModuleMesh) -> mesh::Mesh {
    let (shape, size) = match m.0 {
        MeshShape::Cuboid(size) => (MESH_SHAPE_CUBOID, size.to_array()),
        MeshShape::Sphere { radius } => (MESH_SHAPE_SPHERE, [radius, 0.0, 0.0]),
        MeshShape::Plane { width, depth } => (MESH_SHAPE_PLANE, [width, 0.0, depth]),
    };
    mesh::Mesh { shape, size }
}

/// A color in the ABI layout.
pub fn encode_color(c: &ModuleColor) -> color::Color {
    color::Color { rgba: c.0 }
}

/// A camera in the ABI layout, if its projection is a perspective one.
pub fn encode_camera(p: &Projection) -> Option<camera::Camera> {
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
            let rotation = Vec4::from_array(t.rotation)
                .try_normalize()
                .context(InvalidTransformSnafu { id })?;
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
        id => return UnknownComponentSnafu { id }.fail(),
    })
}

/// Decodes a `REMOVE` payload's list of `u32` (LE) component ids. Fails if the
/// list is torn or names an unknown id.
pub fn decode_ids(payload: &[u8]) -> Result<Vec<ComponentKind>, DecodeComponentsError> {
    ensure!(
        payload.len() % 4 == 0,
        MalformedIdsSnafu { len: payload.len() }
    );
    payload
        .chunks_exact(4)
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
