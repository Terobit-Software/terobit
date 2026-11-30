//! Turns the mesh and color components scripts insert into Bevy render
//! assets (see `terobit_v1_abi::ecs::components::{mesh, color}`).
//!
//! Decoding only inserts [`ScriptMesh`] and [`ScriptColor`], which need no
//! assets. [`apply_script_render`] then builds or reuses the `Mesh` and
//! `StandardMaterial` for them, so decoding works on a bare `World`.

use std::collections::HashMap;

use bevy::{
    asset::{Assets, Handle},
    color::Color,
    ecs::{
        change_detection::DetectChanges,
        component::Component,
        entity::Entity,
        lifecycle::RemovedComponents,
        query::{Changed, Or, With, Without},
        resource::Resource,
        system::{Commands, Query, ResMut},
        world::Ref,
    },
    math::Vec3,
    mesh::{Mesh, Mesh3d, MeshBuilder, Meshable},
    pbr::{MeshMaterial3d, StandardMaterial},
    prelude::AlphaMode,
    shape::{Cuboid, Plane3d, Sphere},
};
use runtime_consts::sandbox::MAX_CACHED_SCRIPT_RENDER_ASSETS;

/// A validated primitive shape from a script's mesh component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeshShape {
    Cuboid(Vec3),
    Sphere { radius: f32 },
    Plane { width: f32, depth: f32 },
}

impl MeshShape {
    fn build(self) -> Mesh {
        match self {
            MeshShape::Cuboid(size) => Cuboid::from_size(size).into(),
            MeshShape::Sphere { radius } => Sphere::new(radius).into(),
            MeshShape::Plane { width, depth } => {
                Plane3d::default().mesh().size(width, depth).build()
            }
        }
    }

    // bit patterns so equal shapes share one asset
    fn key(self) -> (u8, [u32; 3]) {
        match self {
            MeshShape::Cuboid(size) => (0, size.to_array().map(f32::to_bits)),
            MeshShape::Sphere { radius } => (1, [radius.to_bits(), 0, 0]),
            MeshShape::Plane { width, depth } => (2, [width.to_bits(), 0, depth.to_bits()]),
        }
    }
}

/// The mesh a script gave its entity. Becomes a [`Mesh3d`].
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ScriptMesh(pub MeshShape);

/// The color a script gave its entity, in sRGB. Becomes the entity's material
/// once it also has a [`ScriptMesh`].
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ScriptColor(pub [f32; 4]);

/// Shared assets for shapes and colors scripts have used, up to
/// [`MAX_CACHED_SCRIPT_RENDER_ASSETS`] of each.
#[derive(Resource, Default)]
pub struct ScriptRenderCache {
    meshes: HashMap<(u8, [u32; 3]), Handle<Mesh>>,
    materials: HashMap<[u32; 4], Handle<StandardMaterial>>,
}

impl ScriptRenderCache {
    fn mesh(&mut self, assets: &mut Assets<Mesh>, shape: MeshShape) -> Handle<Mesh> {
        let key = shape.key();
        if let Some(handle) = self.meshes.get(&key) {
            return handle.clone();
        }
        let handle = assets.add(shape.build());
        if self.meshes.len() < MAX_CACHED_SCRIPT_RENDER_ASSETS {
            self.meshes.insert(key, handle.clone());
        }
        handle
    }

    fn material(
        &mut self,
        assets: &mut Assets<StandardMaterial>,
        rgba: [f32; 4],
    ) -> Handle<StandardMaterial> {
        let key = rgba.map(f32::to_bits);
        if let Some(handle) = self.materials.get(&key) {
            return handle.clone();
        }
        let [r, g, b, a] = rgba;
        let handle = assets.add(StandardMaterial {
            base_color: Color::srgba(r, g, b, a),
            alpha_mode: if a < 1.0 {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            ..StandardMaterial::default()
        });
        if self.materials.len() < MAX_CACHED_SCRIPT_RENDER_ASSETS {
            self.materials.insert(key, handle.clone());
        }
        handle
    }
}

/// Color of a script mesh with no [`ScriptColor`].
const DEFAULT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// Gives every new or changed [`ScriptMesh`] its `Mesh3d`, and every script
/// mesh whose color changed or was removed its material. Does nothing without
/// the mesh and material asset stores (no render plugins).
#[allow(clippy::type_complexity)]
pub fn apply_script_render(
    mut commands: Commands,
    mut cache: ResMut<ScriptRenderCache>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    changed: Query<
        (Entity, Ref<ScriptMesh>, Option<&ScriptColor>),
        Or<(Changed<ScriptMesh>, Changed<ScriptColor>)>,
    >,
    uncolored: Query<(), (With<ScriptMesh>, Without<ScriptColor>)>,
    mut removed_colors: RemovedComponents<ScriptColor>,
) {
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        removed_colors.clear();
        return;
    };

    for (entity, mesh, color) in &changed {
        let material = cache.material(&mut materials, color.map_or(DEFAULT_COLOR, |c| c.0));
        let mut entity = commands.entity(entity);
        if mesh.is_changed() {
            entity.try_insert(Mesh3d(cache.mesh(&mut meshes, mesh.0)));
        }
        entity.try_insert(MeshMaterial3d(material));
    }

    for entity in removed_colors.read() {
        if uncolored.contains(entity) {
            let material = cache.material(&mut materials, DEFAULT_COLOR);
            commands.entity(entity).try_insert(MeshMaterial3d(material));
        }
    }
}
