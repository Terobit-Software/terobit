/// identifies a component type to the host
pub type ComponentId = u32;

/// A type that can be stored on an entity and used in queries.
pub trait Component {
    /// this component's id
    const ID: ComponentId;
}

/// One component or a tuple of components, e.g. `Transform` or `(Transform,
/// Name)`.
pub trait Components {
    /// the ids of every component in the set
    const IDS: &'static [ComponentId];
}

impl<T: Component> Components for T {
    const IDS: &'static [ComponentId] = &[T::ID];
}

macro_rules! impl_components_for_tuple {
    ($($t:ident),+) => {
        impl<$($t: Component),+> Components for ($($t,)+) {
            const IDS: &'static [ComponentId] = &[$($t::ID),+];
        }
    };
}

impl_components_for_tuple!(A);
impl_components_for_tuple!(A, B);
impl_components_for_tuple!(A, B, C);
impl_components_for_tuple!(A, B, C, D);
impl_components_for_tuple!(A, B, C, D, E);
impl_components_for_tuple!(A, B, C, D, E, F);
impl_components_for_tuple!(A, B, C, D, E, F, G);
impl_components_for_tuple!(A, B, C, D, E, F, G, H);

mod body;
pub use body::*;

mod camera;
pub use camera::*;

mod collider;
pub use collider::*;

mod color;
pub use color::*;

mod light;
pub use light::*;

mod force;
pub use force::*;

mod mesh;
pub use mesh::*;

mod physics_math;

mod transform;
pub use transform::*;

mod velocity;
pub use velocity::*;

#[cfg(test)]
#[allow(
    clippy::many_single_char_names,
    reason = "short names for coordinates and fixtures"
)]
mod tests {
    use super::*;
    use crate::ecs::With;

    struct Name;
    impl Component for Name {
        const ID: ComponentId = 2;
    }

    #[test]
    fn render_components_match_the_abi_layout() {
        use terobit_v1_abi::ecs::components::{camera, color, light, mesh};

        let m = Mesh::plane(2.0, 3.0);
        let abi = mesh::Mesh {
            shape: mesh::MESH_SHAPE_PLANE,
            size: [2.0, 0.0, 3.0],
        };
        assert_eq!(bytemuck::bytes_of(&m), bytemuck::bytes_of(&abi));
        let abi = mesh::Mesh {
            shape: mesh::MESH_SHAPE_CUBOID,
            size: [1.5; 3],
        };
        assert_eq!(
            bytemuck::bytes_of(&Mesh::cube(1.5)),
            bytemuck::bytes_of(&abi)
        );
        let abi = mesh::Mesh {
            shape: mesh::MESH_SHAPE_SPHERE,
            size: [4.0, 0.0, 0.0],
        };
        assert_eq!(
            bytemuck::bytes_of(&Mesh::sphere(4.0)),
            bytemuck::bytes_of(&abi)
        );

        let abi = color::Color {
            rgba: [0.1, 0.2, 0.3, 1.0],
        };
        assert_eq!(
            bytemuck::bytes_of(&Color::rgb(0.1, 0.2, 0.3)),
            bytemuck::bytes_of(&abi)
        );

        let abi = camera::Camera {
            fov_y: 1.0,
            near: 0.1,
            far: 1000.0,
        };
        assert_eq!(
            bytemuck::bytes_of(&Camera::perspective(1.0)),
            bytemuck::bytes_of(&abi)
        );

        let abi = light::DirectionalLight {
            color: [1.0, 0.5, 0.0],
            illuminance: 300.0,
            shadows: 1,
        };
        let l = DirectionalLight::new(300.0)
            .color([1.0, 0.5, 0.0])
            .shadows(true);
        assert_eq!(bytemuck::bytes_of(&l), bytemuck::bytes_of(&abi));
    }

    #[test]
    fn physics_components_match_the_abi_layout() {
        use terobit_v1_abi::ecs::components::{body, collider, force, velocity};

        let b = RigidBody::kinematic_position()
            .gravity_scale(-2.0)
            .damping(0.5, 1.5)
            .lock_translation([true, false, false])
            .lock_rotation([false, false, true])
            .ccd(true)
            .can_sleep(false);
        let abi = body::RigidBody {
            kind: body::BODY_KIND_KINEMATIC_POSITION,
            gravity_scale: -2.0,
            linear_damping: 0.5,
            angular_damping: 1.5,
            locked_axes: body::LOCK_TRANSLATION_X | body::LOCK_ROTATION_Z,
            ccd: 1,
            can_sleep: 0,
        };
        assert_eq!(bytemuck::bytes_of(&b), bytemuck::bytes_of(&abi));
        assert_eq!(b.kind(), BodyKind::KinematicPosition);
        // unlocking clears the bit
        let unlocked = b.lock_translation([false; 3]);
        assert_eq!(
            bytemuck::cast::<_, body::RigidBody>(unlocked).locked_axes,
            body::LOCK_ROTATION_Z
        );

        let c = Collider::capsule(0.5, 0.25)
            .density(2.0)
            .friction(0.1)
            .restitution(0.9)
            .sensor(true)
            .groups(0b01, 0b10)
            .report_events();
        let abi = collider::Collider {
            shape: collider::COLLIDER_SHAPE_CAPSULE,
            size: [0.5, 0.25, 0.0],
            density: 2.0,
            friction: 0.1,
            restitution: 0.9,
            sensor: 1,
            memberships: 0b01,
            filter: 0b10,
            report_events: 1,
        };
        assert_eq!(bytemuck::bytes_of(&c), bytemuck::bytes_of(&abi));
        let abi = collider::Collider {
            shape: collider::COLLIDER_SHAPE_CUBOID,
            size: [0.5; 3],
            density: collider::DEFAULT_DENSITY,
            friction: collider::DEFAULT_FRICTION,
            restitution: 0.0,
            sensor: 0,
            memberships: u32::MAX,
            filter: u32::MAX,
            report_events: 0,
        };
        assert_eq!(
            bytemuck::bytes_of(&Collider::cube(1.0)),
            bytemuck::bytes_of(&abi)
        );
        let s = bytemuck::cast::<_, collider::Collider>(Collider::sphere(2.0));
        assert_eq!(
            (s.shape, s.size),
            (collider::COLLIDER_SHAPE_SPHERE, [2.0, 0.0, 0.0])
        );
        let s = bytemuck::cast::<_, collider::Collider>(Collider::cylinder(1.0, 2.0));
        assert_eq!(
            (s.shape, s.size),
            (collider::COLLIDER_SHAPE_CYLINDER, [1.0, 2.0, 0.0])
        );

        let v = Velocity::new([1.0, 2.0, 3.0], [4.0, 5.0, 6.0]);
        let abi = velocity::Velocity {
            linear: [1.0, 2.0, 3.0],
            angular: [4.0, 5.0, 6.0],
        };
        assert_eq!(bytemuck::bytes_of(&v), bytemuck::bytes_of(&abi));
        let f = ExternalForce::new([1.0, 0.0, 0.0], [0.0, 2.0, 0.0]);
        let abi = force::ExternalForce {
            force: [1.0, 0.0, 0.0],
            torque: [0.0, 2.0, 0.0],
        };
        assert_eq!(bytemuck::bytes_of(&f), bytemuck::bytes_of(&abi));
        let i = ExternalImpulse::new([0.0, 0.0, 3.0], [4.0, 0.0, 0.0]);
        let abi = force::ExternalImpulse {
            linear: [0.0, 0.0, 3.0],
            angular: [4.0, 0.0, 0.0],
        };
        assert_eq!(bytemuck::bytes_of(&i), bytemuck::bytes_of(&abi));
    }

    #[test]
    fn physics_builders_clamp_into_range() {
        use terobit_v1_abi::ecs::components::{body, collider};

        let b = bytemuck::cast::<_, body::RigidBody>(
            RigidBody::dynamic()
                .gravity_scale(f32::INFINITY)
                .damping(-1.0, f32::NAN),
        );
        assert_eq!(b.gravity_scale, body::MAX_GRAVITY_SCALE);
        assert_eq!((b.linear_damping, b.angular_damping), (0.0, 0.0));
        let b = bytemuck::cast::<_, body::RigidBody>(RigidBody::dynamic().gravity_scale(f32::NAN));
        assert_eq!(b.gravity_scale, 1.0);

        let c = bytemuck::cast::<_, collider::Collider>(
            Collider::cuboid(0.0, f32::NAN, 1e9)
                .density(0.0)
                .friction(f32::MAX)
                .restitution(2.0),
        );
        assert_eq!(
            c.size,
            [
                collider::MIN_SHAPE_SIZE,
                collider::MIN_SHAPE_SIZE,
                collider::MAX_SHAPE_SIZE
            ]
        );
        assert_eq!(c.density, collider::MIN_DENSITY);
        assert_eq!(c.friction, collider::MAX_FRICTION);
        assert_eq!(c.restitution, collider::MAX_RESTITUTION);

        assert_eq!(
            Velocity::new([f32::NAN, 0.0, 0.0], [0.0; 3]),
            Velocity::ZERO
        );
        let fast = Velocity::linear([1e6, 0.0, 0.0]).linear_velocity()[0];
        assert!(fast <= 1_000.0 && fast > 999.0, "{fast}");
        assert!(ExternalImpulse::default().is_zero());
        assert!(!ExternalImpulse::linear([1.0, 0.0, 0.0]).is_zero());
        assert_eq!(
            ExternalForce::force([f32::INFINITY, 0.0, 0.0]),
            ExternalForce::ZERO
        );
    }

    #[test]
    fn with_single_and_tuple() {
        assert_eq!(With::<Transform>::COMPONENTS, &[Transform::ID]);
        assert_eq!(
            With::<(Transform, Name)>::COMPONENTS,
            &[Transform::ID, Name::ID]
        );
    }
}
