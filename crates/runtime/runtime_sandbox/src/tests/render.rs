//! Mesh, color, camera and light components, and the render system.

use bevy::{
    asset::{AssetId, Assets},
    camera::{Camera3d, Projection},
    light::DirectionalLight,
    math::Vec3,
    mesh::{Mesh, Mesh3d},
    pbr::{MeshMaterial3d, StandardMaterial},
};
use terobit_v1_abi::{
    commands::{CommandStatus, SPAWN, STATUS_BAD_COMPONENT},
    ecs::components::{
        camera::{self, CAMERA_COMPONENT_ID},
        color::{self, COLOR_COMPONENT_ID},
        light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
        mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_PLANE, MESH_SHAPE_SPHERE},
    },
};

use super::*;
use crate::render::{MeshShape, ModuleColor, ModuleMesh, ModuleRenderCache, apply_module_render};

fn mesh_component(shape: u32, size: [f32; 3]) -> Vec<u8> {
    component(MESH_COMPONENT_ID, mesh::Mesh { shape, size })
}

fn color_component(rgba: [f32; 4]) -> Vec<u8> {
    component(COLOR_COMPONENT_ID, color::Color { rgba })
}

fn camera_component(fov_y: f32, near: f32, far: f32) -> Vec<u8> {
    component(CAMERA_COMPONENT_ID, camera::Camera { fov_y, near, far })
}

fn light_component(color: [f32; 3], illuminance: f32, shadows: u32) -> Vec<u8> {
    component(
        DIRECTIONAL_LIGHT_COMPONENT_ID,
        light::DirectionalLight {
            color,
            illuminance,
            shadows,
        },
    )
}

#[test]
fn render_components_decode_onto_entities() {
    let mut h = Harness::new();

    let mut cube = mesh_component(MESH_SHAPE_CUBOID, [1.0, 2.0, 3.0]);
    cube.extend(color_component([0.5, 0.25, 1.0, 1.0]));
    let (_, cube) = h.spawn(&cube);
    let (_, sphere) = h.spawn(&mesh_component(MESH_SHAPE_SPHERE, [2.0, -1.0, f32::NAN]));
    let (_, plane) = h.spawn(&mesh_component(MESH_SHAPE_PLANE, [4.0, 0.0, 6.0]));
    let (_, camera) = h.spawn(&camera_component(1.0, 0.5, 50.0));
    let (_, light) = h.spawn(&light_component([1.0, 0.5, 0.0], 2_000.0, 1));

    assert_eq!(
        h.world.get::<ModuleMesh>(cube),
        Some(&ModuleMesh(MeshShape::Cuboid(Vec3::new(1.0, 2.0, 3.0))))
    );
    assert_eq!(
        h.world.get::<ModuleColor>(cube),
        Some(&ModuleColor([0.5, 0.25, 1.0, 1.0]))
    );
    // only the sizes a shape uses are checked
    assert_eq!(
        h.world.get::<ModuleMesh>(sphere),
        Some(&ModuleMesh(MeshShape::Sphere { radius: 2.0 }))
    );
    assert_eq!(
        h.world.get::<ModuleMesh>(plane),
        Some(&ModuleMesh(MeshShape::Plane {
            width: 4.0,
            depth: 6.0
        }))
    );

    assert!(h.world.get::<Camera3d>(camera).is_some());
    match h.world.get::<Projection>(camera) {
        Some(Projection::Perspective(p)) => {
            assert_eq!((p.fov, p.near, p.far), (1.0, 0.5, 50.0));
        }
        other => panic!("camera projection is {other:?}"),
    }

    match h.world.get::<DirectionalLight>(light) {
        Some(l) => {
            assert_eq!(l.illuminance, 2_000.0);
            assert!(l.shadow_maps_enabled);
        }
        None => panic!("light has no DirectionalLight"),
    }
}

#[test]
fn bad_render_components_reject_the_whole_spawn() {
    let mut h = Harness::new();
    let pi = core::f32::consts::PI;

    let bad = [
        mesh_component(7, [1.0, 1.0, 1.0]),
        mesh_component(MESH_SHAPE_CUBOID, [1.0, 0.0, 1.0]),
        mesh_component(MESH_SHAPE_CUBOID, [1.0, f32::INFINITY, 1.0]),
        mesh_component(MESH_SHAPE_SPHERE, [-1.0, 0.0, 0.0]),
        mesh_component(MESH_SHAPE_PLANE, [1.0, 1.0, f32::NAN]),
        component(MESH_COMPONENT_ID, [0u8; 15]),
        color_component([f32::NAN, 0.0, 0.0, 1.0]),
        color_component([1.0, -0.1, 0.0, 1.0]),
        camera_component(0.0, 0.1, 10.0),
        camera_component(pi, 0.1, 10.0),
        camera_component(1.0, 0.0, 10.0),
        camera_component(1.0, 5.0, 5.0),
        camera_component(1.0, 0.1, f32::INFINITY),
        light_component([1.0, 1.0, 1.0], -1.0, 0),
        light_component([1.0, f32::NAN, 1.0], 1.0, 0),
        light_component([1.0, 1.0, 1.0], 1.0, 2),
    ];
    let baseline = h.entity_count();
    for bad in &bad {
        // a good component first: it isn't applied either
        let mut components = transform_component();
        components.extend_from_slice(bad);
        let handle = h.take();
        let status = h.apply(&[spawn_record(handle, &components)]);
        assert_eq!(
            status,
            CommandStatus {
                code: STATUS_BAD_COMPONENT,
                record: 0,
                opcode: SPAWN,
            },
            "{bad:?}"
        );
        assert_eq!(h.table().state(handle), None);
    }
    assert_eq!(h.entity_count(), baseline);
    assert_no_reserved(&h, 0);
}

#[test]
fn render_components_can_be_removed() {
    let mut h = Harness::new();
    let mut all = mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]);
    all.extend(color_component([1.0; 4]));
    all.extend(camera_component(1.0, 0.1, 10.0));
    all.extend(light_component([1.0; 3], 1.0, 0));
    let (handle, entity) = h.spawn(&all);
    assert!(h.world.get::<Camera3d>(entity).is_some());

    let status = h.apply(&[remove_record(
        handle,
        &[
            MESH_COMPONENT_ID,
            COLOR_COMPONENT_ID,
            CAMERA_COMPONENT_ID,
            DIRECTIONAL_LIGHT_COMPONENT_ID,
        ],
    )]);

    assert_eq!(status, CommandStatus::OK);
    assert!(h.world.get::<ModuleMesh>(entity).is_none());
    assert!(h.world.get::<ModuleColor>(entity).is_none());
    assert!(h.world.get::<Camera3d>(entity).is_none());
    assert!(h.world.get::<Projection>(entity).is_none());
    assert!(h.world.get::<DirectionalLight>(entity).is_none());
    assert!(h.world.get_entity(entity).is_ok());
}

fn mesh_handle(world: &World, entity: Entity) -> Option<AssetId<Mesh>> {
    world.get::<Mesh3d>(entity).map(|m| m.0.id())
}

fn material(world: &World, entity: Entity) -> Option<[f32; 4]> {
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity)?;
    let materials = world.get_resource::<Assets<StandardMaterial>>()?;
    let c = materials.get(&handle.0)?.base_color.to_srgba();
    Some([c.red, c.green, c.blue, c.alpha])
}

fn material_id(world: &World, entity: Entity) -> Option<AssetId<StandardMaterial>> {
    world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .map(|m| m.0.id())
}

#[test]
fn render_system_builds_shares_and_updates_assets() {
    let mut h = Harness::new();
    h.world.init_resource::<Assets<Mesh>>();
    h.world.init_resource::<Assets<StandardMaterial>>();
    h.world.init_resource::<ModuleRenderCache>();
    let system = h.world.register_system(apply_module_render);
    let run = |world: &mut World| {
        if let Err(e) = world.run_system(system) {
            panic!("render system failed: {e}");
        }
    };

    let cube = mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]);
    let (_, plain) = h.spawn(&cube);
    let mut red_cube = cube.clone();
    red_cube.extend(color_component([1.0, 0.0, 0.0, 1.0]));
    let (_, red) = h.spawn(&red_cube);
    let (red_handle, red_too) = h.spawn(&red_cube);
    run(&mut h.world);

    assert_eq!(material(&h.world, plain), Some([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(material(&h.world, red), Some([1.0, 0.0, 0.0, 1.0]));
    // same shape and color share one asset each
    assert!(mesh_handle(&h.world, plain).is_some());
    assert_eq!(mesh_handle(&h.world, plain), mesh_handle(&h.world, red));
    assert_eq!(material_id(&h.world, red), material_id(&h.world, red_too));
    assert_eq!(h.world.resource::<Assets<Mesh>>().len(), 1);
    assert_eq!(h.world.resource::<Assets<StandardMaterial>>().len(), 2);

    // recolor, then drop the color: back to white, mesh untouched
    let mesh_before = mesh_handle(&h.world, red_too);
    let status = h.apply(&[insert_record(
        red_handle,
        &color_component([0.0, 0.0, 1.0, 1.0]),
    )]);
    assert_eq!(status, CommandStatus::OK);
    run(&mut h.world);
    assert_eq!(material(&h.world, red_too), Some([0.0, 0.0, 1.0, 1.0]));
    assert_eq!(mesh_handle(&h.world, red_too), mesh_before);

    let status = h.apply(&[remove_record(red_handle, &[COLOR_COMPONENT_ID])]);
    assert_eq!(status, CommandStatus::OK);
    run(&mut h.world);
    assert_eq!(material(&h.world, red_too), Some([1.0, 1.0, 1.0, 1.0]));

    // a new shape gets its own mesh
    let status = h.apply(&[insert_record(
        red_handle,
        &mesh_component(MESH_SHAPE_SPHERE, [1.0, 0.0, 0.0]),
    )]);
    assert_eq!(status, CommandStatus::OK);
    run(&mut h.world);
    assert_ne!(mesh_handle(&h.world, red_too), mesh_before);
    assert_eq!(h.world.resource::<Assets<Mesh>>().len(), 2);
}

#[test]
fn render_system_without_asset_stores_does_nothing() {
    let mut h = Harness::new();
    h.world.init_resource::<ModuleRenderCache>();
    let (_, entity) = h.spawn(&mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]));
    let system = h.world.register_system(apply_module_render);
    if let Err(e) = h.world.run_system(system) {
        panic!("render system failed: {e}");
    }
    assert!(h.world.get::<ModuleMesh>(entity).is_some());
    assert!(h.world.get::<Mesh3d>(entity).is_none());
}
