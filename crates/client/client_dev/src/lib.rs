//! Contains client developer plugins.

use bevy::prelude::Plugin;
use clap::Parser;

#[derive(Parser, Debug)]
struct Cli {
    /// Enables developer features.
    #[arg(long, short)]
    dev: bool,
}

/// Client developer plugin. Handles --dev and other flags.
pub struct ClientDevPlugin;

impl Plugin for ClientDevPlugin {
    fn build(&self, _app: &mut bevy::app::App) {
        let cli = Cli::parse();

        if cli.dev {
            #[cfg(feature = "enabled")]
            {
                tracing::info!("\n\n------------------------\n  RUNNING IN DEVELOPER\n MODE, FEATURES ENABLED\n------------------------\n");
            }
            #[cfg(not(feature = "enabled"))]
            {
                tracing::warn!("The --dev flag was enabled, but the client was not built with the dev feature. This is likely a release build.");
            }
        } else {
            tracing::info!("Running in regular mode.");
        }
    }
}
