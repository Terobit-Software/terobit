use crate::ecs::query::QueryParam;

pub trait Component {
    fn name() -> &'static str {
        stringify!(Self)
    }
}
