use std::marker::PhantomData;

use crate::ecs::query::QueryParam;

pub struct Query<Q: QueryParam> {
    pub p: PhantomData<Q>,
}
