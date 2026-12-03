//! Contains client developer plugins.

use bevy::prelude::Plugin;
use clap::Parser;

#[derive(Parser, Debug)]
struct Cli {
    #[arg(long)]
    dev: bool,
}

/// Client developer plugin. Handles --dev and other flags.
pub struct ClientDevPlugin;

impl Plugin for ClientDevPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        let cli = Cli::parse();

        tracing::info!("{:?}", cli);
    }
}
