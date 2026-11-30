pub type ComponentId = u32;

/// A type that can be stored on an entity and used in queries.
pub trait Component {
    const ID: ComponentId;
}

/// One component or a tuple of components, e.g. `Transform` or `(Transform,
/// Name)`.
pub trait Components {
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

mod camera;
pub use camera::*;

mod color;
pub use color::*;

mod light;
pub use light::*;

mod mesh;
pub use mesh::*;

mod transform;
pub use transform::*;

#[cfg(test)]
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
    fn with_single_and_tuple() {
        assert_eq!(With::<Transform>::COMPONENTS, &[Transform::ID]);
        assert_eq!(
            With::<(Transform, Name)>::COMPONENTS,
            &[Transform::ID, Name::ID]
        );
    }
}
