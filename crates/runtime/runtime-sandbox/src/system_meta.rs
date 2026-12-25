use std::collections::HashMap;

pub struct SystemMeta {
    abi_v_major: i32,
    system_name: String,
    queries: Vec<SystemQuery>,
    custom_components: HashMap<String, CustomComponentDefinition>,
    resources: Vec<SystemResource>,
}

impl From<&str> for SystemMeta {
    fn from(value: &str) -> Self {
        let lines = value.lines();

        for line in lines {}

        todo!()
    }
}

impl From<String> for SystemMeta {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

pub struct SystemQuery {
    id: u8,
    arguments: Vec<SystemQueryArgument>,
}

pub enum SystemQueryArgumentType {
    Entity,
    Write,
    Read,
    With,
    Without,
    Changed,
}

pub enum SystemComponentType {
    Builtin,
    Custom,
    None,
}

pub struct SystemQueryArgument {
    first: SystemQueryArgumentType,
    second: SystemComponentType,
}

pub struct CustomComponentDefinition {
    name: String,
    size: i32,
    alignment: i32,
}

pub struct SystemResource {
    ty: SystemComponentType,
    component_name: String,
}
