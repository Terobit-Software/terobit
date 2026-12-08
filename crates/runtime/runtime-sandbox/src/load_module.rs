use bevy::prelude::On;
use runtime_assets::PackSuccessfullyLoadedEvent;

fn new_pack_loaded_observer(event: On<PackSuccessfullyLoadedEvent>) {}
