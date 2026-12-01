use crate::pack::Target;
use crate::registry::{PackAssetReader, PackRegistry};
use crate::{PackReader, RevokedKeys};
use bevy::{asset::io::AssetSourceBuilder, prelude::*};
use runtime_consts::integrity::ROOT_PUBLIC_KEYS;
use runtime_consts::pack::PACK_ASSET_SOURCE;
use std::path::Path;
use tracing::info;

/// reads packs into the `PackRegistry` and serves them as the `pack://` asset
/// source. add it before `AssetPlugin`
pub struct RuntimePackReaderPlugin;

/// asks for the pack or dev directory at `path` to be read into the registry
#[derive(Event)]
pub struct LoadPackFileEvent {
    /// the `.tbpk` file or dev directory
    pub path: Box<Path>,
    /// the side reading the pack, only the shared entries and this side's are
    /// loaded
    pub target: Target,
}

/// a pack was read into the `PackRegistry`, its assets and modules can be
/// loaded now
#[derive(Event)]
pub struct PackReadEvent {
    /// the side that read the pack
    pub target: Target,
}

/// how strictly packs are read. the default is the strictest: no dev
/// directories, no unsigned packs, and only signatures under
/// `ROOT_PUBLIC_KEYS`. a signed pack is always verified, whatever this says
#[derive(Resource, Default)]
pub struct RuntimePackConfig {
    allow_dir_read: bool,
    /// accept `.tbpk` files with no signature section. off by default, only
    /// `dev` builds and tests turn it on
    allow_unsigned: bool,
    /// keys whose certificates are refused, see `RevokedKeys`
    revoked_keys: RevokedKeys,
    /// also trust the insecure dev root, whose private seed is public. only
    /// exists in `dev` builds and tests, and only `--dev` turns it on
    #[cfg(any(test, feature = "dev"))]
    trust_dev_root: bool,
}

impl RuntimePackConfig {
    /// whether dev directories may be read as packs
    #[must_use]
    pub const fn get_allow_dir_read(&self) -> &bool {
        &self.allow_dir_read
    }
    /// sets whether dev directories may be read as packs
    pub fn set_allow_dir_read(&mut self, value: bool) {
        self.allow_dir_read = value;
        info!("RuntimePack allow_dir_read has been set to {}", value);
    }
    /// whether unsigned packs may be read
    #[must_use]
    pub const fn get_allow_unsigned(&self) -> &bool {
        &self.allow_unsigned
    }
    /// sets whether unsigned packs may be read
    pub fn set_allow_unsigned(&mut self, value: bool) {
        self.allow_unsigned = value;
        info!("RuntimePack allow_unsigned has been set to {}", value);
    }
    /// signing keys whose packs are refused
    #[must_use]
    pub const fn get_revoked_keys(&self) -> &RevokedKeys {
        &self.revoked_keys
    }
    /// sets the signing keys whose packs are refused
    pub fn set_revoked_keys(&mut self, value: RevokedKeys) {
        info!("RuntimePack revoked keys set, {} keys revoked", value.len());
        self.revoked_keys = value;
    }

    /// whether the insecure dev root is trusted
    #[cfg(any(test, feature = "dev"))]
    #[must_use]
    pub const fn get_trust_dev_root(&self) -> &bool {
        &self.trust_dev_root
    }
    /// trusts the insecure dev root as well as `ROOT_PUBLIC_KEYS`. anyone can
    /// sign under it, so only `--dev` mode may turn this on
    #[cfg(any(test, feature = "dev"))]
    pub fn set_trust_dev_root(&mut self, value: bool) {
        self.trust_dev_root = value;
        if value {
            tracing::warn!(
                "RuntimePack now trusts the insecure dev root, packs anyone signed with it will load"
            );
        } else {
            info!("RuntimePack trust_dev_root has been set to false");
        }
    }

    /// the root keys a pack's certificate may be signed by:
    /// `ROOT_PUBLIC_KEYS`, plus the dev root in a dev build that turned it on
    #[must_use]
    pub fn trusted_roots(&self) -> Vec<[u8; 32]> {
        let roots = ROOT_PUBLIC_KEYS.to_vec();
        #[cfg(any(test, feature = "dev"))]
        let roots = {
            let mut roots = roots;
            if self.trust_dev_root {
                roots.push(crate::pack::insecure_dev_root::DEV_ROOT_PUBLIC_KEY);
            }
            roots
        };
        roots
    }
}

impl RuntimePackReaderPlugin {
    #[allow(
        clippy::needless_pass_by_value,
        reason = "bevy system params are taken by value"
    )]
    fn scan_pack(
        e: On<LoadPackFileEvent>,
        config: Res<RuntimePackConfig>,
        registry: Res<PackRegistry>,
        mut commands: Commands,
    ) {
        let LoadPackFileEvent { path, target } = e.event();

        if let Err(e) = PackReader::read_pack(path, *target, &config, &registry) {
            tracing::error!(
                "Failed to read pack `{}`, nothing from it was loaded: {}",
                path.display(),
                snafu::Report::from_error(&e)
            );
        } else {
            tracing::info!("Read pack `{}` successfully", path.display());
            commands.trigger(PackReadEvent { target: *target });
        }
    }
}

impl Plugin for RuntimePackReaderPlugin {
    fn build(&self, app: &mut App) {
        let registry = PackRegistry::default();
        app.insert_resource(registry.clone());
        app.register_asset_source(
            PACK_ASSET_SOURCE,
            AssetSourceBuilder::new(move || Box::new(PackAssetReader(registry.clone()))),
        );
        app.add_observer(Self::scan_pack);
        app.init_resource::<RuntimePackConfig>();
    }
}

#[cfg(test)]
mod struct_tests {
    use super::*;

    #[test]
    fn config_defaults_to_no_dir_read() {
        assert!(!*RuntimePackConfig::default().get_allow_dir_read());
    }

    #[test]
    fn config_defaults_to_no_unsigned_packs() {
        assert!(!*RuntimePackConfig::default().get_allow_unsigned());
    }

    /// the dev root's public key, written out so this test means the same
    /// in builds that don't have `insecure_dev_root`
    const DEV_ROOT: [u8; 32] = [
        69, 60, 45, 0, 242, 87, 112, 104, 26, 33, 233, 111, 154, 93, 175, 106, 208, 146, 227, 243,
        180, 230, 82, 122, 174, 42, 56, 151, 232, 199, 8, 2,
    ];

    #[test]
    fn written_out_dev_root_is_the_real_one() {
        assert_eq!(
            DEV_ROOT,
            crate::pack::insecure_dev_root::DEV_ROOT_PUBLIC_KEY
        );
    }

    #[test]
    fn config_defaults_to_only_the_built_in_roots() {
        let config = RuntimePackConfig::default();
        assert_eq!(config.trusted_roots(), ROOT_PUBLIC_KEYS);
        assert!(!config.trusted_roots().contains(&DEV_ROOT));
        assert!(!*config.get_trust_dev_root());
        assert!(config.get_revoked_keys().is_empty());
    }

    #[test]
    fn dev_root_is_only_trusted_once_turned_on() {
        let mut config = RuntimePackConfig::default();
        config.set_trust_dev_root(true);
        assert!(config.trusted_roots().contains(&DEV_ROOT));
        config.set_trust_dev_root(false);
        assert!(!config.trusted_roots().contains(&DEV_ROOT));
    }

    #[test]
    fn every_built_in_root_is_a_valid_strong_key() {
        for root in ROOT_PUBLIC_KEYS {
            let key = ed25519_dalek::VerifyingKey::from_bytes(root);
            assert!(key.is_ok_and(|key| !key.is_weak()));
        }
    }

    #[test]
    fn config_set_allow_unsigned() {
        let mut config = RuntimePackConfig::default();

        config.set_allow_unsigned(true);
        assert!(*config.get_allow_unsigned());

        config.set_allow_unsigned(false);
        assert!(!*config.get_allow_unsigned());
    }

    #[test]
    fn config_set_allow_dir_read() {
        let mut config = RuntimePackConfig::default();

        config.set_allow_dir_read(true);
        assert!(*config.get_allow_dir_read());

        config.set_allow_dir_read(false);
        assert!(!*config.get_allow_dir_read());
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;
    use crate::pack::AssetHandle;
    use crate::registry::{PackAssets, UnknownHandle};
    use bevy::asset::io::Reader;
    use bevy::asset::{AssetLoader, LoadContext, LoadState};
    use bevy::ecs::system::RunSystemOnce;
    use bevy::reflect::TypePath;
    use std::path::PathBuf;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(RuntimePackReaderPlugin);
        app
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("terobit_pack_{}_{}", std::process::id(), name))
    }

    fn load(app: &mut App, path: PathBuf) {
        app.world_mut().trigger(LoadPackFileEvent {
            path: path.into_boxed_path(),
            target: Target::Client,
        });
        app.update();
    }

    #[test]
    fn adds_default_config() {
        let app = app();

        let config = app.world().get_resource::<RuntimePackConfig>();
        assert!(config.is_some());
        assert!(!*config.unwrap().get_allow_dir_read());
    }

    #[test]
    fn keeps_existing_config() {
        let mut app = App::new();
        let mut config = RuntimePackConfig::default();
        config.set_allow_dir_read(true);
        app.insert_resource(config);
        app.add_plugins(RuntimePackReaderPlugin);

        assert!(
            *app.world()
                .resource::<RuntimePackConfig>()
                .get_allow_dir_read()
        );
    }

    #[test]
    fn handles_missing_file() {
        let mut app = app();
        load(&mut app, temp_path("missing.tbpk"));
    }

    #[test]
    fn handles_directory_without_dir_read() {
        let mut app = app();
        load(&mut app, std::env::temp_dir());
    }

    #[test]
    fn handles_directory_with_dir_read() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<RuntimePackConfig>()
            .set_allow_dir_read(true);
        load(&mut app, std::env::temp_dir());
    }

    #[test]
    fn handles_file_shorter_than_header() {
        let path = temp_path("short.tbpk");
        std::fs::write(&path, [0u8; 4]).unwrap();

        let mut app = app();
        load(&mut app, path.clone());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn handles_file_longer_than_header() {
        let path = temp_path("long.tbpk");
        std::fs::write(&path, [0u8; 256]).unwrap();

        let mut app = app();
        load(&mut app, path.clone());

        std::fs::remove_file(&path).unwrap();
    }

    #[derive(Asset, TypePath)]
    struct Bytes(Vec<u8>);

    #[derive(TypePath)]
    struct BytesLoader;

    impl AssetLoader for BytesLoader {
        type Asset = Bytes;
        type Settings = ();
        type Error = std::io::Error;

        async fn load(
            &self,
            reader: &mut dyn Reader,
            (): &(),
            _: &mut LoadContext<'_>,
        ) -> Result<Bytes, Self::Error> {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).await?;
            Ok(Bytes(bytes))
        }

        fn extensions(&self) -> &[&str] {
            &["obj", "mp3"]
        }
    }

    fn basic1() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/examples/source_to_tbpk/basic1")
    }

    /// a client app with basic1 loaded as a dev directory
    fn dev_app() -> App {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            RuntimePackReaderPlugin,
            AssetPlugin::default(),
        ))
        .init_asset::<Bytes>()
        .register_asset_loader(BytesLoader);
        app.finish();
        app.cleanup();

        app.world_mut()
            .resource_mut::<RuntimePackConfig>()
            .set_allow_dir_read(true);
        load(&mut app, basic1());
        app
    }

    /// runs the app until `handle` loads, `None` if it fails
    fn wait_for(app: &mut App, handle: &Handle<Bytes>) -> Option<Vec<u8>> {
        for _ in 0..10_000 {
            app.update();
            match app.world().resource::<AssetServer>().load_state(handle) {
                LoadState::Loaded => {
                    let assets = app.world().resource::<Assets<Bytes>>();
                    return assets.get(handle).map(|bytes| bytes.0.clone());
                }
                LoadState::Failed(_) => return None,
                _ => std::thread::sleep(std::time::Duration::from_millis(1)),
            }
        }
        panic!("asset didn't finish loading");
    }

    fn load_by_handle(app: &mut App, id: &str) -> Result<Handle<Bytes>, UnknownHandle> {
        let handle: AssetHandle = id.parse().unwrap();
        app.world_mut()
            .run_system_once(move |assets: PackAssets| assets.load(&handle))
            .unwrap()
    }

    #[test]
    fn loads_dev_directory_assets_by_handle() {
        let mut app = dev_app();

        let handle = load_by_handle(&mut app, "self:cube").unwrap();

        assert_eq!(
            wait_for(&mut app, &handle),
            Some(std::fs::read(basic1().join("meshes/mesh.obj")).unwrap())
        );
    }

    #[test]
    fn client_cant_load_server_assets() {
        let mut app = dev_app();

        assert!(load_by_handle(&mut app, "self:music").is_err());

        let by_path = app
            .world()
            .resource::<AssetServer>()
            .load("pack://audio/music.mp3");
        assert_eq!(wait_for(&mut app, &by_path), None);
    }
}
