//! `--physics-debug`: every collider drawn as a wireframe in its pose, with
//! Bevy gizmos. only built with the `dev` feature, so never in a release
//! client or the server.
//!
//! - color by body kind: dynamic green, fixed (or no body) grey, position
//!   kinematic blue, velocity kinematic violet
//! - sensors dashed and tinted yellow
//! - sleeping bodies dimmed
//!
//! F9 turns it off and on

use bevy::{
    gizmos::{
        config::{GizmoConfig, GizmoConfigGroup, GizmoLineConfig, GizmoLineStyle},
        AppGizmoBuilder, GizmoPlugin,
    },
    prelude::*,
};
use runtime_physics::{BodyKind, ColliderShape, PhysicsBody, PhysicsCollider, PhysicsWorld};
use tracing::{info, warn};

/// the key that turns the wireframes off and on
pub const TOGGLE: KeyCode = KeyCode::F9;

/// solid colliders
#[derive(Default, Reflect, GizmoConfigGroup)]
struct ColliderGizmos;

/// sensors, dashed
#[derive(Default, Reflect, GizmoConfigGroup)]
struct SensorGizmos;

/// whether the wireframes are drawn
#[derive(Resource, Debug, Clone, Copy)]
pub struct PhysicsDebug {
    /// whether the wireframes are drawn
    pub on: bool,
}

/// adds the wireframes, if the app draws gizmos at all
pub(crate) fn enable(app: &mut App) {
    if !app.is_plugin_added::<GizmoPlugin>() {
        warn!(
            "{} needs gizmos, and this app doesn't draw them; ignoring it",
            client_consts::flags::PHYSICS_DEBUG
        );
        return;
    }
    info!(
        "Drawing collider wireframes, {:?} turns them off and on",
        TOGGLE
    );
    let line = |style| GizmoConfig {
        line: GizmoLineConfig {
            width: 1.5,
            style,
            ..Default::default()
        },
        // a little in front of the meshes they outline
        depth_bias: -0.01,
        ..Default::default()
    };
    app.insert_gizmo_config(ColliderGizmos, line(GizmoLineStyle::Solid));
    app.insert_gizmo_config(
        SensorGizmos,
        line(GizmoLineStyle::Dashed {
            gap_scale: 3.0,
            line_scale: 5.0,
        }),
    );
    app.insert_resource(PhysicsDebug { on: true });
    app.add_systems(Update, (toggle, draw.after(toggle)));
}

fn toggle(keys: Option<Res<ButtonInput<KeyCode>>>, mut debug: ResMut<PhysicsDebug>) {
    if keys.is_some_and(|keys| keys.just_pressed(TOGGLE)) {
        debug.on = !debug.on;
    }
}

/// the color of a collider on a body of `kind` (none: a fixed collider)
fn color(kind: Option<BodyKind>, sensor: bool, sleeping: bool) -> Color {
    let base = match kind {
        Some(BodyKind::Dynamic) => Srgba::rgb(0.3, 0.9, 0.35),
        Some(BodyKind::KinematicPosition) => Srgba::rgb(0.3, 0.55, 1.0),
        Some(BodyKind::KinematicVelocity) => Srgba::rgb(0.75, 0.4, 1.0),
        Some(BodyKind::Fixed) | None => Srgba::rgb(0.65, 0.65, 0.65),
    };
    let base = if sensor {
        base.mix(&Srgba::rgb(1.0, 0.9, 0.2), 0.6)
    } else {
        base
    };
    let base = if sleeping {
        Srgba::new(base.red * 0.4, base.green * 0.4, base.blue * 0.4, 0.6)
    } else {
        base
    };
    base.into()
}

type Colliders<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static PhysicsCollider,
        &'static GlobalTransform,
        Option<&'static PhysicsBody>,
    ),
>;

#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
fn draw(
    debug: Res<PhysicsDebug>,
    colliders: Colliders,
    physics: Option<Res<PhysicsWorld>>,
    mut solid: Gizmos<ColliderGizmos>,
    mut dashed: Gizmos<SensorGizmos>,
) {
    if !debug.on {
        return;
    }
    let sleeping = |entity: Entity| {
        physics.as_ref().is_some_and(|physics| {
            physics
                .body_handle(entity)
                .and_then(|handle| physics.rapier().bodies.get(handle))
                // rapier3d is not a direct dependency, so its method path
                // cannot be named here
                .is_some_and(
                    #[allow(clippy::redundant_closure_for_method_calls)]
                    |body| body.is_sleeping(),
                )
        })
    };
    for (entity, collider, transform, body) in &colliders {
        // physics ignores scale, so the wireframe does too
        let (_, rotation, translation) = transform.to_scale_rotation_translation();
        let pose = Isometry3d::new(translation, rotation);
        let color = color(
            body.map(PhysicsBody::kind),
            collider.sensor(),
            sleeping(entity),
        );
        let gizmos: &mut dyn ShapeGizmos = if collider.sensor() {
            &mut dashed
        } else {
            &mut solid
        };
        gizmos.shape(collider.shape(), pose, color);
    }
}

/// draws one shape, whichever config group
trait ShapeGizmos {
    fn shape(&mut self, shape: ColliderShape, pose: Isometry3d, color: Color);
}

impl<Config: GizmoConfigGroup> ShapeGizmos for Gizmos<'_, '_, Config> {
    fn shape(&mut self, shape: ColliderShape, pose: Isometry3d, color: Color) {
        match shape {
            ColliderShape::Cuboid { half_extents } => {
                let size = Vec3::from_array(half_extents) * 2.0;
                self.primitive_3d(&Cuboid::from_size(size), pose, color);
            }
            ColliderShape::Sphere { radius } => {
                self.sphere(pose, radius, color);
            }
            ColliderShape::Capsule {
                half_height,
                radius,
            } => {
                self.primitive_3d(&Capsule3d::new(radius, half_height * 2.0), pose, color);
            }
            ColliderShape::Cylinder {
                half_height,
                radius,
            } => {
                self.primitive_3d(&Cylinder::new(radius, half_height * 2.0), pose, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_tell_kinds_sensors_and_sleep_apart() {
        let kinds = [
            None,
            Some(BodyKind::Dynamic),
            Some(BodyKind::KinematicPosition),
            Some(BodyKind::KinematicVelocity),
        ];
        let mut seen = Vec::new();
        for kind in kinds {
            for sensor in [false, true] {
                for sleeping in [false, true] {
                    let c = color(kind, sensor, sleeping).to_srgba();
                    assert!(!seen.contains(&c), "{kind:?} {sensor} {sleeping}");
                    seen.push(c);
                }
            }
        }
        assert_eq!(
            color(Some(BodyKind::Fixed), false, false),
            color(None, false, false),
            "a collider with no body is fixed"
        );
    }

    #[test]
    fn without_gizmos_the_flag_is_ignored() {
        let mut app = App::new();
        enable(&mut app);
        assert!(app.world().get_resource::<PhysicsDebug>().is_none());
    }
}
