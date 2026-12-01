use bevy::prelude::*;
use client_consts::flags::DEV;
use runtime_run_flags::RuntimeFlags;

#[cfg(feature = "dev")]
mod dev;
mod pack_file;

/// A plugin handling developer mode.
pub struct ClientDevPlugin;

#[derive(Resource)]
/// A resource defining whether developer mode is enabled or not.
pub struct DeveloperModeStatus {
    value: bool,
}

impl DeveloperModeStatus {
    pub fn get_value(&self) -> &bool {
        &self.value
    }
}

impl Plugin for ClientDevPlugin {
    fn build(&self, app: &mut App) {
        if app
            .world()
            .resource::<RuntimeFlags>()
            .get_flags()
            .contains_key(DEV)
        {
            // if it has both the flag and the feature, enable dev mode
            #[cfg(feature = "dev")]
            {
                dev::enable(app);
                return;
            }
            #[cfg(not(feature = "dev"))]
            tracing::warn!(
                "Ignoring {}, this client was built without the `dev` feature. Build it with `--features dev` (`cargo xtask run client` does) to use developer mode",
                DEV
            );
        }

        // otherwise we run in normal mode
        tracing::info!("Client running in normal mode");
        app.world_mut()
            .insert_resource(DeveloperModeStatus { value: false });

        // normal mode only reads checked packs: no dev directories, no
        // unsigned packs, and no signed pack whose signature wasn't verified.
        // these are the defaults, set again so nothing added earlier can loosen
        // them
        match app
            .world_mut()
            .get_resource_mut::<runtime_assets::RuntimePackConfig>()
        {
            Some(mut config) => {
                config.set_allow_dir_read(false);
                config.set_allow_unsigned(false);
                config.set_require_verified_signature(true);
            }
            None => tracing::warn!(
                "The RuntimePackConfig resource doesn't exist, so normal mode can't make sure packs are checked. Is RuntimePackReaderPlugin added before ClientDevPlugin?"
            ),
        }
        pack_file::load(app);
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;
    use runtime_assets::{LoadPackFileEvent, RuntimePackConfig};
    use std::path::PathBuf;

    fn dev_status(args: &[&str]) -> bool {
        let mut app = App::new();
        app.insert_resource(RuntimeFlags::from_args(
            args.iter().map(|arg| arg.to_string()),
        ));
        app.add_plugins(ClientDevPlugin);

        *app.world().resource::<DeveloperModeStatus>().get_value()
    }

    #[derive(Resource, Default)]
    struct LoadedPacks(Vec<PathBuf>);

    /// builds the app with a `RuntimePackConfig` and records every
    /// `LoadPackFileEvent`
    fn app_with_pack_config(args: &[&str]) -> App {
        let mut app = App::new();
        app.insert_resource(RuntimeFlags::from_args(
            args.iter().map(|arg| arg.to_string()),
        ));
        app.init_resource::<RuntimePackConfig>();
        app.init_resource::<LoadedPacks>();
        app.add_observer(
            |e: On<LoadPackFileEvent>, mut loaded: ResMut<LoadedPacks>| {
                loaded.0.push(e.event().path.to_path_buf());
            },
        );
        app.add_plugins(ClientDevPlugin);
        app
    }

    fn allows_dir_read(app: &App) -> bool {
        *app.world()
            .resource::<RuntimePackConfig>()
            .get_allow_dir_read()
    }

    #[test]
    fn sets_dev_status_false() {
        assert!(!dev_status(&[]));
    }

    fn allows_unsigned(app: &App) -> bool {
        *app.world()
            .resource::<RuntimePackConfig>()
            .get_allow_unsigned()
    }

    #[test]
    fn normal_mode_does_not_allow_dir_read() {
        assert!(!allows_dir_read(&app_with_pack_config(&[])));
    }

    #[test]
    fn normal_mode_does_not_allow_unsigned() {
        assert!(!allows_unsigned(&app_with_pack_config(&[])));
    }

    #[test]
    fn normal_mode_loads_pack_file() {
        let app = app_with_pack_config(&["--pack-file", "game.tbpk"]);

        assert!(!*app.world().resource::<DeveloperModeStatus>().get_value());
        assert_eq!(
            app.world().resource::<LoadedPacks>().0,
            vec![PathBuf::from("game.tbpk")]
        );
    }

    #[test]
    fn normal_mode_requires_verified_signatures() {
        let app = app_with_pack_config(&[]);
        assert!(
            *app.world()
                .resource::<RuntimePackConfig>()
                .get_require_verified_signature()
        );
    }

    #[test]
    fn normal_mode_without_pack_file_loads_nothing() {
        let app = app_with_pack_config(&[]);
        assert!(app.world().resource::<LoadedPacks>().0.is_empty());
    }

    #[cfg(not(feature = "dev"))]
    #[test]
    fn dev_flag_is_ignored_without_dev_feature() {
        let app = app_with_pack_config(&["--dev", "--pack-file", "game.tbpk"]);

        assert!(!*app.world().resource::<DeveloperModeStatus>().get_value());
        assert!(!allows_dir_read(&app));
        assert!(!allows_unsigned(&app));
        // loaded in normal mode, with every check on
        assert_eq!(
            app.world().resource::<LoadedPacks>().0,
            vec![PathBuf::from("game.tbpk")]
        );
    }

    #[cfg(feature = "dev")]
    mod dev {
        use super::*;

        #[test]
        fn sets_dev_status_true() {
            assert!(dev_status(&["--dev"]));
        }

        #[test]
        fn dev_mode_allows_dir_read() {
            assert!(allows_dir_read(&app_with_pack_config(&["--dev"])));
        }

        #[test]
        fn dev_mode_allows_unsigned() {
            assert!(allows_unsigned(&app_with_pack_config(&["--dev"])));
        }

        #[test]
        fn dev_mode_doesnt_require_verified_signatures() {
            let app = app_with_pack_config(&["--dev"]);
            assert!(
                !*app
                    .world()
                    .resource::<RuntimePackConfig>()
                    .get_require_verified_signature()
            );
        }

        #[test]
        fn dev_mode_without_pack_config_does_not_panic() {
            assert!(dev_status(&["--dev", "--pack-file", "game.tbpk"]));
        }

        #[test]
        fn dev_mode_loads_pack_file() {
            let app = app_with_pack_config(&["--dev", "--pack-file", "game.tbpk"]);

            assert_eq!(
                app.world().resource::<LoadedPacks>().0,
                vec![PathBuf::from("game.tbpk")]
            );
        }

        #[test]
        fn dev_mode_loads_first_pack_file_only() {
            let app = app_with_pack_config(&["--dev", "--pack-file", "a.tbpk", "b.tbpk"]);

            assert_eq!(
                app.world().resource::<LoadedPacks>().0,
                vec![PathBuf::from("a.tbpk")]
            );
        }

        #[test]
        fn dev_mode_without_pack_file_loads_nothing() {
            let app = app_with_pack_config(&["--dev"]);

            assert!(app.world().resource::<LoadedPacks>().0.is_empty());
        }

        #[test]
        fn pack_file_flag_without_value_loads_nothing() {
            let app = app_with_pack_config(&["--dev", "--pack-file"]);

            assert!(*app.world().resource::<DeveloperModeStatus>().get_value());
            assert!(app.world().resource::<LoadedPacks>().0.is_empty());
        }
    }

    /// `--pack-file` run through the real pack reader
    mod pack_loading {
        use super::*;
        use ed25519_dalek::SigningKey;
        use runtime_assets::pack::writers::{PackSigner, PackWriter};
        use runtime_assets::pack::{Certificate, Purpose, Target};
        use runtime_assets::registry::PackRegistry;
        use runtime_assets::{PackReadEvent, RuntimePackReaderPlugin};
        use std::path::Path;

        fn basic1() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../tests/examples/source_to_tbpk/basic1")
        }

        /// a temp file, removed when dropped
        struct Temp(PathBuf);

        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        /// basic1's client pack, signed with a key no root certified
        fn pack(name: &str, signed: bool) -> Temp {
            let mut writer = PackWriter::new();
            if signed {
                let key = SigningKey::from_bytes(&[7; 32]);
                let cert = Certificate::new(
                    Purpose::Pack,
                    key.verifying_key().to_bytes(),
                    [0; 8],
                    [0; 64],
                );
                writer = writer.with_signer(PackSigner::new(key, cert).unwrap());
            }
            writer
                .load_manifest(basic1().join("manifest.toml"))
                .unwrap();
            writer.build_tbpk(Target::Client).unwrap();
            let out = Temp(std::env::temp_dir().join(format!(
                "terobit_client_dev_{}_{name}.tbpk",
                std::process::id()
            )));
            writer.write_tbpk_out(&out.0).unwrap();
            out
        }

        #[derive(Resource, Default)]
        struct ReadPacks(usize);

        /// runs the client's plugins with `args` and returns whether a pack
        /// was read into the registry
        fn reads(args: &[&str]) -> bool {
            let mut app = App::new();
            app.insert_resource(RuntimeFlags::from_args(
                args.iter().map(|arg| arg.to_string()),
            ));
            app.add_plugins(RuntimePackReaderPlugin);
            app.init_resource::<ReadPacks>();
            app.add_observer(|_: On<PackReadEvent>, mut read: ResMut<ReadPacks>| read.0 += 1);
            app.add_plugins(ClientDevPlugin);
            app.world_mut().flush();

            let read = app.world().resource::<ReadPacks>().0 == 1;
            let cube = "self:cube".parse().unwrap();
            let registered = app
                .world()
                .resource::<PackRegistry>()
                .resolve(&cube)
                .is_some();
            assert_eq!(read, registered, "read event and registry disagree");
            read
        }

        fn path(p: &Path) -> &str {
            p.to_str().unwrap()
        }

        #[test]
        fn normal_mode_rejects_a_dev_directory() {
            assert!(!reads(&["--pack-file", path(&basic1())]));
        }

        #[test]
        fn normal_mode_rejects_an_unsigned_archive() {
            let pack = pack("normal_unsigned", false);
            assert!(!reads(&["--pack-file", path(&pack.0)]));
        }

        /// signatures aren't verified until pack loading step 3, so normal
        /// mode refuses every signed pack until then
        #[test]
        fn normal_mode_rejects_a_signed_but_unverified_archive() {
            let pack = pack("normal_signed", true);
            assert!(!reads(&["--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_an_unsigned_archive() {
            let pack = pack("dev_unsigned", false);
            assert!(reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_a_signed_archive() {
            let pack = pack("dev_signed", true);
            assert!(reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_a_dev_directory() {
            assert!(reads(&["--dev", "--pack-file", path(&basic1())]));
        }
    }
}
