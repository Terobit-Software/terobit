use std::path::PathBuf;

use bevy::{
    ecs::system::Res,
    prelude::{Commands, Event, On},
};

use crate::PackRegistry;

#[derive(Event)]
pub struct LoadPackFromPath {
    pub path: PathBuf,
}

pub(crate) fn requested_load_pack_from_path(
    event: On<LoadPackFromPath>,
    mut registry: Res<PackRegistry>,
) {
    let path = &event.path;
    
}
