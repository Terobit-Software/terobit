//! Contains client developer plugins.

use std::path::PathBuf;

use bevy::prelude::Plugin;
use clap::Parser;
use runtime_assets::LoadPackFromPathEvent;

#[derive(Parser, Debug)]
struct Cli {
    /// Enables developer features.
    #[arg(long, short)]
    dev: bool,
    /// Load a pack file from command line.
    /// Can also be a directory with a `manifest.toml` file.
    /// Requires `--dev` to be enabled.
    #[arg(long, short)]
    pack: Option<PathBuf>,
}

/// Client developer plugin. Handles --dev and other flags.
pub struct ClientDevPlugin;

impl Plugin for ClientDevPlugin {
    // allow unused because of the `enabled` feature blocking
    #[allow(unused_variables)]
    fn build(&self, app: &mut bevy::app::App) {
        tracing::info!("ClientDevPlugin added");
        let cli = Cli::parse();

        if cli.dev {
            #[cfg(feature = "enabled")]
            {
                tracing::info!("\n\n------------------------\n  RUNNING IN DEVELOPER\n MODE, FEATURES ENABLED\n------------------------\n");
            }
            #[cfg(not(feature = "enabled"))]
            {
                tracing::warn!("The --dev flag was enabled, but the client was not built with the dev feature. This is likely a release build, so --dev will not work.");
                return;
            }
        } else {
            tracing::info!("Running in regular mode.");
            return;
        }

        // interpreted as "unreachable" since `--features enabled` isnt in code
        // editors
        #[allow(unreachable_code)]
        match cli.pack {
            Some(path) => {
                tracing::info!("Loading a pack by command line, path is {}", path.display());

                if !path.exists() || !path.is_absolute() {
                    tracing::error!(
                        "Pack at path {} does not exist, ignoring --pack",
                        path.display()
                    )
                } else {
                    app.world_mut().trigger(LoadPackFromPathEvent { path });
                }
            }
            None => {}
        }
    }
}
