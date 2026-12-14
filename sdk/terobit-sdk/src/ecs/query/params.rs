use crate::ecs::Component;

pub struct ParameterDefinition {
    pub is_mut: bool,
    pub name: &'static str,
}

pub trait QueryParam {
    fn get_components() -> Vec<ParameterDefinition>;
}

impl QueryParam for A where A: Component {}
