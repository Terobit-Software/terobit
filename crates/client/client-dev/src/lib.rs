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
        if let Some(path) = cli.pack {
            tracing::info!("Loading a pack by command line, path is {}", path.display());

            if !path.exists() || !path.is_absolute() {
                tracing::error!(
                    "Pack at path {} does not exist, ignoring --pack",
                    path.display()
                );
            } else {
                app.world_mut().trigger(LoadPackFromPathEvent { path });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once(&"terobit-client").chain(args))
    }

    #[test]
    fn everything_is_off_by_default() {
        let cli = parse(&[]).unwrap();
        assert!(!cli.dev);
        assert!(cli.pack.is_none());
    }

    #[test]
    fn dev_has_a_long_and_short_flag() {
        assert!(parse(&["--dev"]).unwrap().dev);
        assert!(parse(&["-d"]).unwrap().dev);
    }

    #[test]
    fn pack_has_a_long_and_short_flag() {
        for flag in ["--pack", "-p"] {
            let cli = parse(&["--dev", flag, "/some/pack"]).unwrap();
            assert_eq!(cli.pack.as_deref(), Some(Path::new("/some/pack")));
        }
    }

    #[test]
    fn pack_keeps_spaces_in_the_path() {
        let cli = parse(&["--dev", "--pack", "/a dir/pack"]).unwrap();
        assert_eq!(cli.pack.as_deref(), Some(Path::new("/a dir/pack")));
    }

    #[test]
    fn pack_needs_a_path() {
        assert!(parse(&["--dev", "--pack"]).is_err());
    }

    #[test]
    fn unknown_arguments_are_errors() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["stray"]).is_err());
    }
}
