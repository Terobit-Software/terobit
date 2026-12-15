use terobit_sdk_macros::Component;
extern crate self as terobit_sdk;

pub struct ParameterDefinition {
    pub is_mut: bool,
    pub name: &'static str,
}

pub trait QueryParam {
    fn get_components() -> Vec<ParameterDefinition>;
}

impl<A: crate::ecs::Component> QueryParam for &A {
    fn get_components() -> Vec<ParameterDefinition> {
        vec![ParameterDefinition {
            is_mut: false,
            name: A::name(),
        }]
    }
}

impl<A: crate::ecs::Component> QueryParam for &mut A {
    fn get_components() -> Vec<ParameterDefinition> {
        vec![ParameterDefinition {
            is_mut: true,
            name: A::name(),
        }]
    }
}

macro_rules! impl_query_param_tuple {
    ($($T:ident),+) => {
        impl<$($T: QueryParam),+> QueryParam for ($($T,)+) {
            fn get_components() -> Vec<ParameterDefinition> {
                Vec::new().into_iter()
                $(
                    .chain($T::get_components())

                )
                +.collect()
            }
        }
    };
}

impl_query_param_tuple!(A);
impl_query_param_tuple!(A, B);
impl_query_param_tuple!(A, B, C);
impl_query_param_tuple!(A, B, C, D);
impl_query_param_tuple!(A, B, C, D, E);
impl_query_param_tuple!(A, B, C, D, E, F);
impl_query_param_tuple!(A, B, C, D, E, F, G);
impl_query_param_tuple!(A, B, C, D, E, F, G, H);

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Component)]
    struct Transform;
    #[derive(Component)]
    struct Health;
    #[derive(Component)]
    struct Velocity;
    #[derive(Component)]
    struct Mana;
    #[derive(Component)]
    struct Name;
    #[derive(Component)]
    struct Parent;
    #[derive(Component)]
    struct Speed;
    #[derive(Component)]
    struct Armor;

    /// Flattens definitions into `(name, is_mut)` pairs so they can be
    /// compared with `assert_eq!`.
    fn defs<Q: QueryParam>() -> Vec<(&'static str, bool)> {
        Q::get_components()
            .into_iter()
            .map(|d| (d.name, d.is_mut))
            .collect()
    }

    #[test]
    fn shared_ref_is_read() {
        assert_eq!(defs::<&Health>(), vec![("Health", false)]);
    }

    #[test]
    fn mut_ref_is_write() {
        assert_eq!(defs::<&mut Health>(), vec![("Health", true)]);
    }

    #[test]
    fn single_ref_returns_exactly_one_definition() {
        assert_eq!(defs::<&Transform>().len(), 1);
        assert_eq!(defs::<&mut Transform>().len(), 1);
    }

    #[test]
    fn one_element_tuple_matches_bare_param() {
        assert_eq!(defs::<(&Mana,)>(), defs::<&Mana>());
        assert_eq!(defs::<(&mut Mana,)>(), defs::<&mut Mana>());
    }

    #[test]
    fn tuple_of_reads() {
        assert_eq!(
            defs::<(&Transform, &Health)>(),
            vec![("Transform", false), ("Health", false)]
        );
    }

    #[test]
    fn tuple_of_writes() {
        assert_eq!(
            defs::<(&mut Transform, &mut Health)>(),
            vec![("Transform", true), ("Health", true)]
        );
    }

    #[test]
    fn mixed_tuple_keeps_order_and_mutability() {
        assert_eq!(
            defs::<(&mut Transform, &Health, &Velocity, &mut Mana, &Name)>(),
            vec![
                ("Transform", true),
                ("Health", false),
                ("Velocity", false),
                ("Mana", true),
                ("Name", false),
            ]
        );
    }

    #[test]
    fn order_follows_tuple_not_component() {
        assert_eq!(
            defs::<(&Health, &Transform)>(),
            vec![("Health", false), ("Transform", false)]
        );
    }

    #[test]
    fn largest_tuple_returns_all_eight() {
        assert_eq!(
            defs::<(
                &Transform,
                &mut Health,
                &Velocity,
                &mut Mana,
                &Name,
                &mut Parent,
                &Speed,
                &mut Armor,
            )>(),
            vec![
                ("Transform", false),
                ("Health", true),
                ("Velocity", false),
                ("Mana", true),
                ("Name", false),
                ("Parent", true),
                ("Speed", false),
                ("Armor", true),
            ]
        );
    }

    #[test]
    fn nested_tuples_flatten_in_order() {
        assert_eq!(
            defs::<((&Transform, &mut Health), &Velocity)>(),
            vec![("Transform", false), ("Health", true), ("Velocity", false)]
        );
    }
}
