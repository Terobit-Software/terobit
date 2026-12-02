//! Differential fuzz harness for the command, DIRECT and MIRROR paths.
//!
//! [`run`] plays one [`FuzzInput`] through two sides, each its own `World`,
//! module state and guest memory, built identically:
//!
//! - the DIRECT side writes components with DIRECT `set` and `set_range`
//! - the MIRROR side writes the same components into its mirror's columns and
//!   sets dirty bits, which are applied at writeback
//!
//! Everything else (command buffers, host changes between stages, garbage in
//! the handle pool, notice and status pointers) is the same on both. A pure
//! Rust `model::Model` tracks what every module entity's components should
//! be. After every flush and every stage the harness asserts (see
//! `side::Pair::check`):
//!
//! - both sides, and the model, agree on every module entity's components
//! - both sides have the same handle table, pool and notice queue
//! - both sides got the same command statuses and write acceptances
//! - entities the module doesn't own are untouched
//! - nothing is left bound after a stage: no world pointer, no DIRECT views
//! - both sides got the same physics query results and handle call codes, and
//!   every hit's handle is the module's own for its own entity and a read-only
//!   one otherwise
//!
//! Both worlds have physics, stepped before every stage without writing
//! anything back, so queries hit the module's colliders and others' while
//! the model still predicts every component.
//!
//! A failed check panics, which the fuzzer records as a crash. Places where
//! the modes are allowed to differ are named where they are handled: an
//! invalid value inside a DIRECT range (all or nothing) against MIRROR's per
//! row writeback, and garbage the guest writes into its own mirror.
//!
//! Built for tests and with the `fuzzing` feature only.

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use arbitrary::Arbitrary;
use terobit_v1_abi::ecs::components::{
    body::{self, RIGID_BODY_COMPONENT_ID},
    camera::{self, CAMERA_COMPONENT_ID},
    collider::{self, COLLIDER_COMPONENT_ID},
    color::{self, COLOR_COMPONENT_ID},
    force::{self, EXTERNAL_FORCE_COMPONENT_ID, EXTERNAL_IMPULSE_COMPONENT_ID},
    light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
    mesh::{self, MESH_COMPONENT_ID},
    transform::{self, TRANSFORM_COMPONENT_ID},
    velocity::{self, VELOCITY_COMPONENT_ID},
};

use crate::commands::util::decode_components::ComponentKind;

mod model;
pub mod seed;
mod side;

/// Caps on the shape of one case, so each runs in a few milliseconds.
const MAX_SEEDS: usize = 24;
const MAX_STAGES: usize = 6;
const MAX_OPS: usize = 32;
const MAX_HOST_OPS: usize = 6;
const MAX_COMPS: usize = 6;
const MAX_TERMS: usize = 6;
const MAX_BYTES: usize = 64;

/// A float, biased towards values that pass validation.
#[derive(Debug, Clone, Copy, Arbitrary)]
pub enum F {
    /// `n / 4`.
    Small(i8),
    Bits(u32),
    /// 0, -0, NaN, ±inf, a subnormal, max.
    Special(u8),
}

impl F {
    #[must_use]
    pub fn get(self) -> f32 {
        match self {
            Self::Small(n) => f32::from(n) / 4.0,
            Self::Bits(bits) => f32::from_bits(bits),
            Self::Special(s) => [
                0.0,
                -0.0,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                1e-40,
                f32::MAX,
            ][s as usize % 7],
        }
    }
}

/// One component record: its kind (or an unknown id), raw values, and
/// sometimes a torn length.
#[derive(Debug, Clone, Arbitrary)]
pub struct Comp {
    /// 0 to 9 pick a known component, anything else an unknown id.
    pub kind: u8,
    pub f: [F; 10],
    /// Mesh shape, light shadows, body kind and flags, collider shape,
    /// sensor and `report_events`; the unknown id otherwise.
    pub tag: u8,
    /// Drop this many bytes off the end (mostly 0).
    pub torn: u8,
}

/// The known component `kind` picks, if any.
#[must_use]
pub const fn kind_of(kind: u8) -> Option<ComponentKind> {
    Some(match kind {
        0 => ComponentKind::Transform,
        1 => ComponentKind::Mesh,
        2 => ComponentKind::Color,
        3 => ComponentKind::Camera,
        4 => ComponentKind::DirectionalLight,
        5 => ComponentKind::RigidBody,
        6 => ComponentKind::Collider,
        7 => ComponentKind::Velocity,
        8 => ComponentKind::ExternalForce,
        9 => ComponentKind::ExternalImpulse,
        _ => return None,
    })
}

impl Comp {
    /// The record's component id.
    #[must_use]
    pub fn id(&self) -> u32 {
        kind_of(self.kind).map_or_else(
            || 11 + u32::from(self.tag),
            super::commands::util::decode_components::ComponentKind::id,
        )
    }

    /// The component's data, in the ABI layout of `kind` (its own kind if
    /// `None`), torn if asked.
    pub fn data_as(&self, kind: Option<ComponentKind>) -> Vec<u8> {
        let f = self.f.map(F::get);
        let mut data = match kind.or_else(|| kind_of(self.kind)) {
            Some(ComponentKind::Transform) => bytemuck::bytes_of(&transform::Transform {
                translation: [f[0], f[1], f[2]],
                rotation: [f[3], f[4], f[5], f[6]],
                scale: [f[7], f[8], f[9]],
            })
            .to_vec(),
            Some(ComponentKind::Mesh) => bytemuck::bytes_of(&mesh::Mesh {
                shape: u32::from(self.tag % 4),
                size: [f[0], f[1], f[2]],
            })
            .to_vec(),
            Some(ComponentKind::Color) => bytemuck::bytes_of(&color::Color {
                rgba: [f[0], f[1], f[2], f[3]],
            })
            .to_vec(),
            Some(ComponentKind::Camera) => bytemuck::bytes_of(&camera::Camera {
                fov_y: f[0],
                near: f[1],
                far: f[2],
            })
            .to_vec(),
            Some(ComponentKind::DirectionalLight) => bytemuck::bytes_of(&light::DirectionalLight {
                color: [f[0], f[1], f[2]],
                illuminance: f[3],
                shadows: u32::from(self.tag % 3),
            })
            .to_vec(),
            Some(ComponentKind::RigidBody) => bytemuck::bytes_of(&body::RigidBody {
                // 4 is an unknown kind
                kind: u32::from(self.tag % 5),
                gravity_scale: f[0],
                linear_damping: f[1],
                angular_damping: f[2],
                // bit 6 is not a lock
                locked_axes: u32::from(self.tag) & 0x7f,
                ccd: u32::from(self.tag / 5 % 3),
                can_sleep: u32::from(self.tag / 15 % 3),
            })
            .to_vec(),
            Some(ComponentKind::Collider) => {
                let shape = u32::from(self.tag % 5);
                let mut size = [f[0], f[1], f[2]];
                // mostly the zeros the shape needs in the sizes it doesn't use
                if self.tag & 0x80 == 0 {
                    let used = match shape {
                        0 => 3,
                        1 => 1,
                        _ => 2,
                    };
                    for part in size.iter_mut().skip(used) {
                        *part = 0.0;
                    }
                }
                bytemuck::bytes_of(&collider::Collider {
                    shape,
                    size,
                    density: f[3],
                    friction: f[4],
                    restitution: f[5],
                    sensor: u32::from(self.tag / 5 % 3),
                    memberships: f[6].to_bits(),
                    filter: f[7].to_bits(),
                    // 2 is out of range, like a sensor of 2
                    report_events: u32::from(self.tag / 15 % 3),
                })
                .to_vec()
            }
            Some(ComponentKind::Velocity) => bytemuck::bytes_of(&velocity::Velocity {
                linear: [f[0], f[1], f[2]],
                angular: [f[3], f[4], f[5]],
            })
            .to_vec(),
            Some(ComponentKind::ExternalForce) => bytemuck::bytes_of(&force::ExternalForce {
                force: [f[0], f[1], f[2]],
                torque: [f[3], f[4], f[5]],
            })
            .to_vec(),
            Some(ComponentKind::ExternalImpulse) => bytemuck::bytes_of(&force::ExternalImpulse {
                linear: [f[0], f[1], f[2]],
                angular: [f[3], f[4], f[5]],
            })
            .to_vec(),
            None => vec![self.tag; 8],
        };
        // tear only rarely, so most records are well formed
        if self.torn > 250 {
            let cut = usize::from(self.torn - 250).min(data.len());
            data.truncate(data.len() - cut);
        }
        data
    }

    /// The `id, len, data` record SPAWN and INSERT take.
    #[must_use]
    pub fn record(&self) -> Vec<u8> {
        let data = self.data_as(None);
        let mut out = self.id().to_le_bytes().to_vec();
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }
}

/// An entity in the world before the module runs.
#[derive(Debug, Clone, Arbitrary)]
pub struct Seed {
    /// 0 and 1: the module's (spawned through commands); 2: a host entity;
    /// 3: another module's.
    pub owner: u8,
    pub comps: Vec<Comp>,
}

/// What the module does during a stage.
#[derive(Debug, Clone, Arbitrary)]
pub enum Op {
    Spawn(Vec<Comp>),
    Despawn(u8),
    Insert(u8, Vec<Comp>),
    /// Component ids: 0 to 9 known, the rest unknown.
    Remove(u8, Vec<u8>),
    /// A record with any opcode and payload.
    Raw {
        opcode: u8,
        payload: Vec<u8>,
    },
    /// Bytes appended to the buffer as they are, usually tearing it.
    Torn(Vec<u8>),
    Flush,
    /// Writes one component of one entity, through DIRECT `set` or the mirror.
    Write {
        target: u8,
        comp: Comp,
    },
    /// DIRECT `set_range` over rows `first..`, or the same rows in the mirror.
    WriteRange {
        first: u8,
        comps: Vec<Comp>,
    },
    /// Reads every row through DIRECT `get_range` and checks it.
    Read,
    /// Any DIRECT call with any arguments, on the DIRECT side, read only.
    DirectRaw {
        call: u8,
        args: [i32; 6],
    },
    /// Garbage into the mirror header, columns or bitsets (MIRROR side).
    ScribbleMirror {
        at: u16,
        bytes: Vec<u8>,
    },
    /// Garbage into the handle pool (both sides).
    ScribblePool {
        at: u16,
        bytes: Vec<u8>,
    },
    /// A physics query on both sides: `kind` picks raycast, `raycast_all`,
    /// shapecast or overlap; `f` is the position, direction, max distance
    /// and shape sizes; `tag` the shape and whether to turn it; `flags` the
    /// request flags; `exclude` a held handle; `capacity` the hits that fit.
    Query {
        kind: u8,
        f: [F; 10],
        tag: u8,
        flags: u8,
        exclude: u8,
        capacity: u8,
    },
    /// `handle_get` of component `kind` through a held handle, own or
    /// read-only.
    HandleGet {
        target: u8,
        kind: u8,
    },
    /// `handle_release` of a held handle, read-only or not.
    Release(u8),
    /// An INSERT, REMOVE, DESPAWN or SPAWN naming a read-only handle, which
    /// must reject its buffer.
    ForeignCommand {
        target: u8,
        which: u8,
    },
}

/// What host code does to the module's entities between stages.
#[derive(Debug, Clone, Arbitrary)]
pub enum HostOp {
    /// Inserts or replaces a component, if the value is valid.
    Insert {
        target: u8,
        comp: Comp,
    },
    Remove {
        target: u8,
        kind: u8,
    },
    Despawn(u8),
    /// Despawns an entity the module doesn't own, which holders of a
    /// read-only handle to it hear about as a notice.
    DespawnForeign(u8),
}

#[derive(Debug, Clone, Arbitrary)]
pub struct Stage {
    pub host: Vec<HostOp>,
    pub ops: Vec<Op>,
    /// Where the host writes despawn notices and the command status; near
    /// the guest's buffers, or anywhere.
    pub notices_ptr: u16,
    pub status_ptr: u16,
    /// Where the host writes contact notices in scratch memory, which may
    /// not fit.
    pub contacts_ptr: u16,
    /// Physics ticks before the stage, 1 to 3, each routing its contact
    /// events.
    pub ticks: u8,
}

/// One fuzz case.
#[derive(Debug, Clone, Arbitrary)]
pub struct FuzzInput {
    pub seeds: Vec<Seed>,
    /// The query both sides use: `(access, kind)`, raw.
    pub terms: Vec<(u8, u8)>,
    pub stages: Vec<Stage>,
}

/// Plays `input` through both sides and checks them after every flush and
/// stage. Panics on the first disagreement or broken invariant.
pub fn run(input: &FuzzInput) {
    side::Pair::new(input).run(input);
}

/// The ids of the ten known components, by `kind_of` index.
pub const KNOWN_IDS: [u32; 10] = [
    TRANSFORM_COMPONENT_ID,
    MESH_COMPONENT_ID,
    COLOR_COMPONENT_ID,
    CAMERA_COMPONENT_ID,
    DIRECTIONAL_LIGHT_COMPONENT_ID,
    RIGID_BODY_COMPONENT_ID,
    COLLIDER_COMPONENT_ID,
    VELOCITY_COMPONENT_ID,
    EXTERNAL_FORCE_COMPONENT_ID,
    EXTERNAL_IMPULSE_COMPONENT_ID,
];
