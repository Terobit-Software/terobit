use bevy::prelude::*;
use client_consts::flags::PACK_FILE;
use runtime_assets::RuntimePackConfig;
use tracing::{info, warn};

use crate::DeveloperModeStatus;

/// lets the client read dev directories and loads `--pack-file`
pub(crate) fn enable(app: &mut App) {
    info!(
        "\n\n--------------------------------\nClient running in DEVELOPER mode\n--------------------------------\n"
    );
    app.world_mut()
        .insert_resource(DeveloperModeStatus { value: true });

    // get the pack config, and allow dev dirs, unsigned packs, and packs
    // signed under the insecure dev root. signed packs are still verified
    if let Some(mut config) = app.world_mut().get_resource_mut::<RuntimePackConfig>() {
        config.set_allow_dir_read(true);
        config.set_allow_unsigned(true);
        config.set_trust_dev_root(true);
    } else {
        warn!(
            "Developer mode couldn't allow reading dev directories, unsigned packs or dev signed packs, the RuntimePackConfig resource doesn't exist. Is RuntimePackReaderPlugin added before ClientDevPlugin?"
        )
    }

    if !crate::pack_file::load(app) {
        warn!(
            "Developer mode is on but no pack will be loaded, pass `{} <path to .tbpk or dev directory>` to load one",
            PACK_FILE
        );
    }
}
