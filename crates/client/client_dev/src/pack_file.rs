//! `--pack-file`, shared by normal and developer mode

use bevy::prelude::*;
use client_consts::flags::PACK_FILE;
use runtime_assets::LoadPackFileEvent;
use runtime_assets::pack::Target;
use runtime_run_flags::RuntimeFlags;
use std::path::{Path, PathBuf};
use tracing::{error, info, warn};

/// the first `PACK_FILE` path, `None` if the flag wasn't given or had no path
pub(crate) fn pack_file(flags: &RuntimeFlags) -> Option<Box<Path>> {
    let values = flags.get_flags().get(PACK_FILE)?;
    match values.as_slice() {
        // no path provided
        [] => {
            error!(
                "{} was given without a path, expected `{} <path to .tbpk or dev directory>`. No pack will be loaded",
                PACK_FILE, PACK_FILE
            );
            None
        }
        // get only the first one and return that
        [first, rest @ ..] => {
            if !rest.is_empty() {
                warn!(
                    "{} was given {} paths, only the first (`{first}`) is loaded, ignoring {rest:?}",
                    PACK_FILE,
                    values.len()
                );
            }
            Some(PathBuf::from(first).into_boxed_path())
        }
    }
}

/// loads the `--pack-file` pack as the client side, if one was given.
/// returns whether a load was triggered
pub(crate) fn load(app: &mut App) -> bool {
    match pack_file(app.world().resource::<RuntimeFlags>()) {
        Some(path) => {
            info!("Loading pack `{}` from {}", path.display(), PACK_FILE);
            app.world_mut().trigger(LoadPackFileEvent {
                path,
                target: Target::Client,
            });
            true
        }
        None => false,
    }
}
