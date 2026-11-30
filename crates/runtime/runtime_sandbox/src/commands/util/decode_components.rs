//! Decodes the component list a guest attaches to a `SPAWN` or `INSERT`
//! payload, and the id list of a `REMOVE` payload (see
//! `terobit_v1_abi::commands`).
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
    ecs::system::EntityCommands,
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

    #[snafu(display("component id list is {len} bytes, not a whole number of 4 byte ids"))]
    MalformedIds { len: usize },
}

/// Decodes every component in `payload` and inserts it onto `entity`.
///
/// Unknown component ids are skipped with a warning, so a guest built against
/// a newer SDK still runs. Stops at the first malformed record; components
/// before it have already been inserted.
pub fn insert_components(
    entity: &mut EntityCommands,
    mut payload: &[u8],
) -> Result<(), DecodeComponentsError> {
    let total = payload.len();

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

        insert_component(entity, id, data)?;
        payload = rest;
    }

    Ok(())
}

/// Decodes one component and inserts it. Add new components here.
fn insert_component(
    entity: &mut EntityCommands,
    id: u32,
    data: &[u8],
) -> Result<(), DecodeComponentsError> {
    match id {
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
            entity.try_insert(Transform {
                translation,
                rotation: Quat::from_vec4(rotation),
                scale,
            });
        }
        MESH_COMPONENT_ID => {
            let m: mesh::Mesh = read(id, data)?;
            entity.try_insert(ScriptMesh(mesh_shape(id, m)?));
        }
        COLOR_COMPONENT_ID => {
            let c: color::Color = read(id, data)?;
            ensure!(
                c.rgba.iter().all(|v| v.is_finite() && *v >= 0.0),
                OutOfRangeSnafu { id, name: "color" }
            );
            entity.try_insert(ScriptColor(c.rgba));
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
            entity.try_insert((
                Camera3d::default(),
                Projection::Perspective(PerspectiveProjection {
                    fov: c.fov_y,
                    near: c.near,
                    far: c.far,
                    ..PerspectiveProjection::default()
                }),
            ));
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
            let [r, g, b] = l.color;
            entity.try_insert(DirectionalLight {
                color: Color::srgb(r, g, b),
                illuminance: l.illuminance,
                shadow_maps_enabled: l.shadows == 1,
                ..DirectionalLight::default()
            });
        }
        id => tracing::warn!(
            "unknown guest component id {} ({} bytes), skipping",
            id,
            data.len()
        ),
    }

    Ok(())
}

/// Decodes a `REMOVE` payload's list of `u32` (LE) component ids.
pub fn decode_ids(payload: &[u8]) -> Result<Vec<u32>, DecodeComponentsError> {
    ensure!(
        payload.len() % 4 == 0,
        MalformedIdsSnafu { len: payload.len() }
    );
    Ok(payload
        .chunks_exact(4)
        .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect())
}

/// Removes each of `ids` from `entity`. Unknown ids are skipped with a
/// warning.
pub fn remove_components(entity: &mut EntityCommands, ids: &[u32]) {
    for id in ids {
        remove_component(entity, *id);
    }
}

/// Removes one component by id. Add new components here, next to
/// [`insert_component`].
fn remove_component(entity: &mut EntityCommands, id: u32) {
    match id {
        TRANSFORM_COMPONENT_ID => {
            entity.try_remove::<Transform>();
        }
        MESH_COMPONENT_ID => {
            entity.try_remove::<(ScriptMesh, Mesh3d, MeshMaterial3d<StandardMaterial>)>();
        }
        COLOR_COMPONENT_ID => {
            entity.try_remove::<ScriptColor>();
        }
        CAMERA_COMPONENT_ID => {
            entity.try_remove::<(Camera3d, Camera, Projection)>();
        }
        DIRECTIONAL_LIGHT_COMPONENT_ID => {
            entity.try_remove::<DirectionalLight>();
        }
        id => tracing::warn!("unknown guest component id {} to remove, skipping", id),
    }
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
