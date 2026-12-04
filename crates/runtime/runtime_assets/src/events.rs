use std::path::PathBuf;

use bevy::prelude::{Commands, Event, On};

#[derive(Event)]
pub struct LoadPackFromPath {
    path: PathBuf,
}

pub(crate) fn requested_load_pack_from_path(event: On<LoadPackFromPath>, mut commands: Commands) {}
