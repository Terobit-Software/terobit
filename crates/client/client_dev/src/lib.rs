//! Developer mode for the client: reading dev directories as packs,
//! trusting the dev root, and the physics debug view.

use bevy::prelude::*;
use client_consts::flags::{DEV, PHYSICS_DEBUG};
use runtime_consts::integrity::ROOT_PUBLIC_KEYS;
use runtime_run_flags::RuntimeFlags;

#[cfg(feature = "dev")]
mod dev;
mod pack_file;
#[cfg(feature = "dev")]
pub mod physics_debug;

/// A plugin handling developer mode.
pub struct ClientDevPlugin;

#[derive(Resource)]
/// A resource defining whether developer mode is enabled or not.
pub struct DeveloperModeStatus {
    value: bool,
}

impl DeveloperModeStatus {
    /// whether developer mode is on
    #[must_use]
    pub const fn get_value(&self) -> &bool {
        &self.value
    }
}

impl Plugin for ClientDevPlugin {
    fn build(&self, app: &mut App) {
        let physics_debug = app
            .world()
            .resource::<RuntimeFlags>()
            .get_flags()
            .contains_key(PHYSICS_DEBUG);
        if physics_debug {
            // the wireframes don't need --dev, only a dev build
            #[cfg(feature = "dev")]
            physics_debug::enable(app);
            #[cfg(not(feature = "dev"))]
            tracing::warn!(
                "Ignoring {}, this client was built without the `dev` feature",
                PHYSICS_DEBUG
            );
        }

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

        // normal mode only reads packs signed under a built in root: no dev
        // directories, no unsigned packs, and never the dev root. these are
        // the defaults, set again so nothing added earlier can loosen them
        if let Some(mut config) = app
            .world_mut()
            .get_resource_mut::<runtime_assets::RuntimePackConfig>()
        {
            config.set_allow_dir_read(false);
            config.set_allow_unsigned(false);
            #[cfg(feature = "dev")]
            config.set_trust_dev_root(false);
            if ROOT_PUBLIC_KEYS.is_empty() {
                tracing::warn!(
                    "This build trusts no root keys yet (ROOT_PUBLIC_KEYS is empty), so normal mode will refuse every pack. Until the real root key is added, run a dev build with {} to load packs",
                    DEV
                );
            }
        } else {
            tracing::warn!(
                "The RuntimePackConfig resource doesn't exist, so normal mode can't make sure packs are checked. Is RuntimePackReaderPlugin added before ClientDevPlugin?"
            );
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
            args.iter().map(std::string::ToString::to_string),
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
            args.iter().map(std::string::ToString::to_string),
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
    fn normal_mode_trusts_only_the_built_in_roots() {
        let app = app_with_pack_config(&[]);
        assert_eq!(
            app.world().resource::<RuntimePackConfig>().trusted_roots(),
            ROOT_PUBLIC_KEYS
        );
    }

    #[test]
    fn normal_mode_without_pack_file_loads_nothing() {
        let app = app_with_pack_config(&[]);
        assert_eq!(
            app.world().resource::<LoadedPacks>().0,
            [] as [std::path::PathBuf; 0]
        );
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
        fn dev_mode_trusts_the_dev_root() {
            let app = app_with_pack_config(&["--dev"]);
            let config = app.world().resource::<RuntimePackConfig>();
            assert!(*config.get_trust_dev_root());
            assert!(
                config
                    .trusted_roots()
                    .contains(&runtime_assets::pack::insecure_dev_root::DEV_ROOT_PUBLIC_KEY)
            );
        }

        #[test]
        fn normal_mode_of_a_dev_build_doesnt_trust_the_dev_root() {
            let mut app = App::new();
            app.insert_resource(RuntimeFlags::from_args(std::iter::empty()));
            let mut config = RuntimePackConfig::default();
            // even if something turned it on before the plugin ran
            config.set_trust_dev_root(true);
            app.insert_resource(config);
            app.add_plugins(ClientDevPlugin);
            assert!(
                !*app
                    .world()
                    .resource::<RuntimePackConfig>()
                    .get_trust_dev_root()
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

            assert_eq!(
                app.world().resource::<LoadedPacks>().0,
                [] as [std::path::PathBuf; 0]
            );
        }

        #[test]
        fn pack_file_flag_without_value_loads_nothing() {
            let app = app_with_pack_config(&["--dev", "--pack-file"]);

            assert!(*app.world().resource::<DeveloperModeStatus>().get_value());
            assert_eq!(
                app.world().resource::<LoadedPacks>().0,
                [] as [std::path::PathBuf; 0]
            );
        }
    }

    /// `--pack-file` run through the real pack reader
    mod pack_loading {
        use super::*;
        use ed25519_dalek::SigningKey;
        use runtime_assets::pack::insecure_dev_root::DEV_ROOT_SEED;
        use runtime_assets::pack::writers::{PackSigner, PackWriter, certify};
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

        /// how a test pack is signed
        #[derive(Clone, Copy)]
        enum Signed {
            No,
            /// with a key the dev root certified
            DevRoot,
            /// with a key whose certificate no root signed
            Forged,
        }

        /// basic1's client pack
        fn pack(name: &str, signed: Signed) -> Temp {
            let mut writer = PackWriter::new();
            let key = SigningKey::from_bytes(&[7; 32]);
            let public = key.verifying_key().to_bytes();
            let cert = match signed {
                Signed::No => None,
                Signed::DevRoot => Some(certify(
                    &SigningKey::from_bytes(&DEV_ROOT_SEED),
                    Purpose::Pack,
                    public,
                )),
                Signed::Forged => Some(Certificate::new(Purpose::Pack, public, [0; 8], [0; 64])),
            };
            if let Some(cert) = cert {
                writer = writer.with_signer(PackSigner::new(key, cert).unwrap());
            }
            writer
                .load_manifest(&basic1().join("manifest.toml"))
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
                args.iter().map(std::string::ToString::to_string),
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
            let pack = pack("normal_unsigned", Signed::No);
            assert!(!reads(&["--pack-file", path(&pack.0)]));
        }

        /// normal mode never trusts the dev root, dev build or not. with
        /// `ROOT_PUBLIC_KEYS` empty it refuses every signed pack
        #[test]
        fn normal_mode_rejects_a_dev_root_signed_archive() {
            let pack = pack("normal_dev_signed", Signed::DevRoot);
            assert!(!reads(&["--pack-file", path(&pack.0)]));
        }

        #[test]
        fn normal_mode_rejects_a_forged_archive() {
            let pack = pack("normal_forged", Signed::Forged);
            assert!(!reads(&["--pack-file", path(&pack.0)]));
        }

        #[cfg(not(feature = "dev"))]
        #[test]
        fn dev_flag_without_the_dev_feature_rejects_a_dev_root_signed_archive() {
            let pack = pack("nodev_dev_signed", Signed::DevRoot);
            assert!(!reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_an_unsigned_archive() {
            let pack = pack("dev_unsigned", Signed::No);
            assert!(reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_a_dev_root_signed_archive() {
            let pack = pack("dev_signed", Signed::DevRoot);
            assert!(reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        /// signed packs are always verified, dev mode or not
        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_rejects_a_forged_archive() {
            let pack = pack("dev_forged", Signed::Forged);
            assert!(!reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        /// every odd thing a player could pass as `--pack-file`: none may
        /// load, hang or panic, in either mode
        fn odd_pack_files() -> (Temp, Temp, Vec<String>) {
            let garbage = Temp(std::env::temp_dir().join(format!(
                "terobit_client_dev_{}_garbage.tbpk",
                std::process::id()
            )));
            std::fs::write(&garbage.0, b"definitely not a pack").unwrap();
            let empty_dir = Temp(std::env::temp_dir().join(format!(
                "terobit_client_dev_{}_empty_dir",
                std::process::id()
            )));
            let _ = std::fs::create_dir_all(&empty_dir.0);
            let mut paths: Vec<String> = [
                "",
                " ",
                ".",
                "..",
                "/",
                "nope.tbpk",
                "a\nb.tbpk",
                "\0",
                "~/game.tbpk",
                "C:\\game.tbpk",
                "file:///game.tbpk",
                "https://example.com/game.tbpk",
            ]
            .map(String::from)
            .to_vec();
            paths.push("x".repeat(4096));
            paths.push(format!("{}/", "a".repeat(255)).repeat(20));
            paths.push(path(&garbage.0).to_owned());
            paths.push(path(&empty_dir.0).to_owned());
            #[cfg(unix)]
            paths.extend(["/dev/null".to_owned(), "/dev/zero".to_owned()]);
            (garbage, empty_dir, paths)
        }

        #[test]
        fn normal_mode_survives_odd_pack_files() {
            let (_garbage, _dir, paths) = odd_pack_files();
            for p in &paths {
                assert!(!reads(&["--pack-file", p]), "{p:?}");
            }
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_survives_odd_pack_files() {
            let (_garbage, _dir, paths) = odd_pack_files();
            for p in &paths {
                assert!(!reads(&["--dev", "--pack-file", p]), "{p:?}");
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_fifo_pack_file_doesnt_hang_the_client() {
            let fifo = Temp(std::env::temp_dir().join(format!(
                "terobit_client_dev_{}_pack.fifo",
                std::process::id()
            )));
            let _ = std::fs::remove_file(&fifo.0);
            let made = std::process::Command::new("mkfifo").arg(&fifo.0).status();
            if !made.is_ok_and(|s| s.success()) {
                return;
            }
            assert!(!reads(&["--pack-file", path(&fifo.0)]));
            #[cfg(feature = "dev")]
            assert!(!reads(&["--dev", "--pack-file", path(&fifo.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn a_pack_with_spaces_and_unicode_in_its_path_loads() {
            let pack = pack("dev_ünï cødé", Signed::No);
            assert!(path(&pack.0).contains("ünï cødé"));
            assert!(reads(&["--dev", "--pack-file", path(&pack.0)]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn only_the_first_pack_file_is_loaded_even_if_it_fails() {
            let good = pack("dev_second_good", Signed::No);
            assert!(!reads(&[
                "--dev",
                "--pack-file",
                "nope.tbpk",
                path(&good.0)
            ]));
        }

        #[test]
        fn pack_file_given_as_one_equals_argument_isnt_recognised() {
            let good = pack("normal_equals", Signed::No);
            let arg = format!("--pack-file={}", path(&good.0));
            assert!(!reads(&[&arg]));
        }

        #[cfg(feature = "dev")]
        #[test]
        fn dev_mode_loads_a_dev_directory() {
            assert!(reads(&["--dev", "--pack-file", path(&basic1())]));
        }
    }
}
