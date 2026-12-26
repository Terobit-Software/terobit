use std::collections::HashMap;

/// The metadata of a single system, as exported by its guest module. The text
/// format is documented in `terobit-sdk-macros`.
pub struct SystemMeta {
    /// ABI version the module or SDK uses, from `abiv <version_number>`.
    abi_v_major: i32,
    /// Name of the system, from `system <system_id>`. One unbroken string of 1
    /// to 64 characters.
    system_name: String,
    /// Queries this system requests.
    queries: Vec<SystemQuery>,
    /// Guest-defined components, keyed by name. Builtin components are already
    /// known to the host and are not listed.
    custom_components: HashMap<String, CustomComponentDefinition>,
    /// Resources this system requests.
    resources: Vec<SystemResource>,
    /// Message readers this system requests.
    message_readers: Vec<SystemMessageReader>,
    /// Message writers this system requests.
    message_writers: Vec<SystemMessageWriter>,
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

/// A query requested by a system: `query <query_id> ...[contents]... endquery`.
pub struct SystemQuery {
    /// Id of the query, between 0 and 15, inclusive.
    id: u8,
    /// The parameters and filters between `query` and `endquery`.
    arguments: Vec<SystemQueryArgument>,
}

/// The kind of a line inside a query definition.
pub enum SystemQueryArgumentType {
    /// `entity`: the entity id. Only used by the SDK, the host discards it.
    Entity,
    /// `write`: mutable access to a component.
    Write,
    /// `read`: immutable access to a component.
    Read,
    /// `with`: the entity must have the component. Gives no access to it.
    With,
    /// `without`: the entity must not have the component.
    Without,
    /// `changed`: the component must have changed.
    Changed,
}

/// Where a component, resource or event is defined.
pub enum SystemComponentType {
    /// `builtin`: defined by the host.
    Builtin,
    /// `custom`: defined by the guest.
    Custom,
    /// No component, for arguments that take none, like `entity`.
    None,
}

/// A query parameter (`<read|write> <builtin|custom> <Name>`), a query filter
/// (`<with|without|changed> <builtin|custom> <Name>`), or `entity`.
pub struct SystemQueryArgument {
    /// The access or filter requested.
    first: SystemQueryArgumentType,
    /// Where the component is defined.
    second: SystemComponentType,
}

/// A guest-defined component: `component <Name> <size> <alignment>`.
pub struct CustomComponentDefinition {
    /// Name of the component, starting with an uppercase letter.
    name: String,
    /// Size of the component in bytes.
    size: i32,
    /// Alignment of the component in bytes.
    alignment: i32,
}

/// A resource requested by a system: `res <builtin|custom> <Name>`.
pub struct SystemResource {
    /// Where the resource is defined.
    ty: SystemComponentType,
    /// Name of the resource.
    component_name: String,
}

/// A message reader requested by a system:
/// `msgr <builtin|custom> <ChannelName/EventName> <msgr_id>`.
pub struct SystemMessageReader {
    /// Id of the reader.
    id: u8,
    /// Where the event is defined.
    ty: SystemComponentType,
    /// Name of the channel or event this reader subscribes to.
    event_name: String,
}

/// A message writer requested by a system:
/// `msgw <builtin|custom> <ChannelName/EventName> <msgw_id>`.
pub struct SystemMessageWriter {
    /// Id of the writer.
    id: u8,
    /// Where the event is defined.
    ty: SystemComponentType,
    /// Name of the channel or event this writer sends to.
    event_name: String,
}
