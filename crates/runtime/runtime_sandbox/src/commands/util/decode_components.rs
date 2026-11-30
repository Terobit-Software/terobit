//! Decodes and checks the component list a guest attaches to a `SPAWN` or
//! `INSERT` payload, and the id list of a `REMOVE` payload (see
//! `terobit_v1_abi::commands`), without touching the world. The results are
//! inserted or removed once the whole buffer has been checked.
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
    ecs::world::EntityWorldMut,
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

use crate::render::{MeshShape, ScriptColor, ScriptMesh};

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
    /// Inserts the component, replacing one the entity already has.
    pub fn insert(self, entity: &mut EntityWorldMut) {
        match self {
            Decoded::Transform(t) => {
                entity.insert(t);
            }
            Decoded::Mesh(shape) => {
                entity.insert(ScriptMesh(shape));
            }
            Decoded::Color(rgba) => {
                entity.insert(ScriptColor(rgba));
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

/// A component id a `REMOVE` can name. Add new components here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removable {
    Transform,
    Mesh,
    Color,
    Camera,
    DirectionalLight,
}

impl Removable {
    fn from_id(id: u32) -> Result<Self, DecodeComponentsError> {
        Ok(match id {
            TRANSFORM_COMPONENT_ID => Removable::Transform,
            MESH_COMPONENT_ID => Removable::Mesh,
            COLOR_COMPONENT_ID => Removable::Color,
            CAMERA_COMPONENT_ID => Removable::Camera,
            DIRECTIONAL_LIGHT_COMPONENT_ID => Removable::DirectionalLight,
            id => return UnknownComponentSnafu { id }.fail(),
        })
    }

    /// Removes the component, if the entity has it.
    pub fn remove(self, entity: &mut EntityWorldMut) {
        match self {
            Removable::Transform => {
                entity.remove::<Transform>();
            }
            Removable::Mesh => {
                entity.remove::<(ScriptMesh, Mesh3d, MeshMaterial3d<StandardMaterial>)>();
            }
            Removable::Color => {
                entity.remove::<ScriptColor>();
            }
            Removable::Camera => {
                entity.remove::<(Camera3d, Camera, Projection)>();
            }
            Removable::DirectionalLight => {
                entity.remove::<DirectionalLight>();
            }
        }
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
fn decode_component(id: u32, data: &[u8]) -> Result<Decoded, DecodeComponentsError> {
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
pub fn decode_ids(payload: &[u8]) -> Result<Vec<Removable>, DecodeComponentsError> {
    ensure!(
        payload.len() % 4 == 0,
        MalformedIdsSnafu { len: payload.len() }
    );
    payload
        .chunks_exact(4)
        .map(|chunk| {
            Removable::from_id(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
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
