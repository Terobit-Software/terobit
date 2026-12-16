use bevy::prelude::On;
use runtime_assets::PackSuccessfullyLoadedEvent;

const fn new_pack_loaded_observer(_event: On<PackSuccessfullyLoadedEvent>) {}
