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

        tracing::info!("\n\n------------------------\n  RUNNING IN DEVELOPER\n MODE, FEATURES ENABLED\n------------------------\n");
    }
}
