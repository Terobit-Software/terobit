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
    ecs::system::EntityCommands,
    math::{Quat, Vec3, Vec4},
    transform::components::Transform,
};
use snafu::{OptionExt, Snafu, ensure};
use terobit_v1_abi::ecs::components::transform::{self, TRANSFORM_COMPONENT_ID};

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
        id => tracing::warn!("unknown guest component id {} to remove, skipping", id),
    }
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
