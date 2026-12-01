//! A pure Rust model of what every module entity's components should be.
//!
//! It only follows the records the harness built itself. A buffer the host
//! accepted that held raw records can't be followed, so the model is reset
//! from the DIRECT side then ([`Model::reset_from`]), and the MIRROR side is
//! still checked against it.

use std::collections::HashMap;

use bevy::{
    camera::{Camera3d, Projection},
    color::Color,
    ecs::world::{EntityRef, World},
    light::DirectionalLight,
    transform::components::Transform,
};
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity,
};
use terobit_v1_abi::handles::Handle;

use crate::{
    commands::util::decode_components::{
        ComponentKind, Decoded, decode_component, encode_body, encode_camera, encode_collider,
        encode_color, encode_force, encode_impulse, encode_light, encode_mesh, encode_transform,
        encode_velocity,
    },
    handles::HandleTable,
    render::{ModuleColor, ModuleMesh},
};

/// An entity's components, by [`index`].
pub type Cells = [Option<Decoded>; 10];

/// Position of `kind` in [`Cells`].
pub fn index(kind: ComponentKind) -> usize {
    match kind {
        ComponentKind::Transform => 0,
        ComponentKind::Mesh => 1,
        ComponentKind::Color => 2,
        ComponentKind::Camera => 3,
        ComponentKind::DirectionalLight => 4,
        ComponentKind::RigidBody => 5,
        ComponentKind::Collider => 6,
        ComponentKind::Velocity => 7,
        ComponentKind::ExternalForce => 8,
        ComponentKind::ExternalImpulse => 9,
    }
}

/// One command record, as the harness built it.
#[derive(Debug, Clone)]
pub enum Rec {
    Spawn(Handle, Vec<(u32, Vec<u8>)>),
    Despawn(Handle),
    Insert(Handle, Vec<(u32, Vec<u8>)>),
    Remove(Handle, Vec<u32>),
    /// Raw or torn bytes the model can't follow.
    Unknown,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Model {
    pub entities: HashMap<Handle, Cells>,
}

fn decoded(id: u32, data: &[u8], what: &str) -> Decoded {
    match decode_component(id, data) {
        Ok(d) => d,
        Err(e) => panic!("the host accepted a {what} with a component the model rejects: {e}"),
    }
}

/// Sets `kind` in `cells`. Bevy's camera and directional light, and the
/// physics body and collider, require a `Transform`, so inserting one adds
/// an identity one if there is none. The motion components don't.
pub fn put(cells: &mut Cells, kind: ComponentKind, value: Decoded) {
    cells[index(kind)] = Some(value);
    if matches!(
        kind,
        ComponentKind::Camera
            | ComponentKind::DirectionalLight
            | ComponentKind::RigidBody
            | ComponentKind::Collider
    ) && cells[0].is_none()
    {
        cells[0] = Some(Decoded::Transform(Transform::default()));
    }
}

fn kind(id: u32) -> Option<ComponentKind> {
    ComponentKind::from_id(id).ok()
}

impl Model {
    /// Applies a buffer the host accepted. Returns `false` if it held
    /// records the model can't follow.
    pub fn apply(&mut self, records: &[Rec]) -> bool {
        if records.iter().any(|r| matches!(r, Rec::Unknown)) {
            return false;
        }
        for record in records {
            match record {
                Rec::Spawn(handle, comps) => {
                    let mut cells = Cells::default();
                    for (id, data) in comps {
                        if let Some(k) = kind(*id) {
                            put(&mut cells, k, decoded(*id, data, "spawn"));
                        }
                    }
                    self.entities.insert(*handle, cells);
                }
                Rec::Despawn(handle) => {
                    self.entities.remove(handle);
                }
                Rec::Insert(handle, comps) => {
                    if let Some(cells) = self.entities.get_mut(handle) {
                        for (id, data) in comps {
                            if let Some(k) = kind(*id) {
                                put(cells, k, decoded(*id, data, "insert"));
                            }
                        }
                    }
                }
                Rec::Remove(handle, ids) => {
                    if let Some(cells) = self.entities.get_mut(handle) {
                        for id in ids {
                            if let Some(k) = kind(*id) {
                                cells[index(k)] = None;
                            }
                        }
                    }
                }
                Rec::Unknown => {}
            }
        }
        true
    }

    /// The model as `world` and `table` have it now.
    pub fn reset_from(&mut self, world: &World, table: &HandleTable) {
        self.entities = snapshot(world, table);
    }
}

/// Every bound handle's components in `world`.
pub fn snapshot(world: &World, table: &HandleTable) -> HashMap<Handle, Cells> {
    table
        .bound_slots()
        .filter_map(|(handle, entity)| world.get_entity(entity).ok().map(|e| (handle, cells_of(e))))
        .collect()
}

/// An entity's components, as the host decoded them.
pub fn cells_of(e: EntityRef) -> Cells {
    let mut cells = Cells::default();
    if let Some(t) = e.get::<Transform>() {
        cells[0] = Some(Decoded::Transform(*t));
    }
    if let Some(m) = e.get::<ModuleMesh>() {
        cells[1] = Some(Decoded::Mesh(m.0));
    }
    if let Some(c) = e.get::<ModuleColor>() {
        cells[2] = Some(Decoded::Color(c.0));
    }
    if e.contains::<Camera3d>()
        && let Some(Projection::Perspective(p)) = e.get::<Projection>()
    {
        cells[3] = Some(Decoded::Camera {
            fov_y: p.fov,
            near: p.near,
            far: p.far,
        });
    }
    if let Some(l) = e.get::<DirectionalLight>() {
        let c = l.color.to_srgba();
        cells[4] = Some(Decoded::DirectionalLight {
            color: [c.red, c.green, c.blue],
            illuminance: l.illuminance,
            shadows: l.shadow_maps_enabled,
        });
    }
    if let Some(b) = e.get::<PhysicsBody>() {
        cells[5] = Some(Decoded::RigidBody(*b));
    }
    if let Some(c) = e.get::<PhysicsCollider>() {
        cells[6] = Some(Decoded::Collider(*c));
    }
    if let Some(v) = e.get::<PhysicsVelocity>() {
        cells[7] = Some(Decoded::Velocity(*v));
    }
    if let Some(f) = e.get::<PhysicsExternalForce>() {
        cells[8] = Some(Decoded::ExternalForce(*f));
    }
    if let Some(i) = e.get::<PhysicsExternalImpulse>() {
        cells[9] = Some(Decoded::ExternalImpulse(*i));
    }
    cells
}

/// `value` in the ABI layout, as `get` and a mirror sync would write it.
pub fn abi_bytes(value: &Decoded) -> Vec<u8> {
    match *value {
        Decoded::Transform(t) => bytemuck::bytes_of(&encode_transform(&t)).to_vec(),
        Decoded::Mesh(shape) => bytemuck::bytes_of(&encode_mesh(&ModuleMesh(shape))).to_vec(),
        Decoded::Color(rgba) => bytemuck::bytes_of(&encode_color(&ModuleColor(rgba))).to_vec(),
        Decoded::Camera { fov_y, near, far } => {
            let projection = Projection::Perspective(bevy::camera::PerspectiveProjection {
                fov: fov_y,
                near,
                far,
                ..Default::default()
            });
            encode_camera(&projection)
                .map(|c| bytemuck::bytes_of(&c).to_vec())
                .unwrap_or_default()
        }
        Decoded::DirectionalLight {
            color: [r, g, b],
            illuminance,
            shadows,
        } => {
            let l = DirectionalLight {
                color: Color::srgb(r, g, b),
                illuminance,
                shadow_maps_enabled: shadows,
                ..Default::default()
            };
            bytemuck::bytes_of(&encode_light(&l)).to_vec()
        }
        Decoded::RigidBody(b) => bytemuck::bytes_of(&encode_body(&b)).to_vec(),
        Decoded::Collider(c) => bytemuck::bytes_of(&encode_collider(&c)).to_vec(),
        Decoded::Velocity(v) => bytemuck::bytes_of(&encode_velocity(&v)).to_vec(),
        Decoded::ExternalForce(f) => bytemuck::bytes_of(&encode_force(&f)).to_vec(),
        Decoded::ExternalImpulse(i) => bytemuck::bytes_of(&encode_impulse(&i)).to_vec(),
    }
}
