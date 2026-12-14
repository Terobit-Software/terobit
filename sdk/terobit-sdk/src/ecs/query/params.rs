use crate::ecs::Component;

pub struct ParameterDefinition {
    pub is_mut: bool,
    pub name: &'static str,
}

pub trait QueryParam {
    fn get_components() -> Vec<ParameterDefinition>;
}

macro_rules! impl_query_param_tuple {
    ($($T:ident),+) => {
        impl<$($T: QueryParam),+> QueryParam for ($($T,)+) {
            fn get_components() -> Vec<ParameterDefinition> {
                todo!() // you: combine each $T::get_components()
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
