//! the example dev directories in `tests/examples/source_to_tbpk`, used as
//! real input to the whole pipeline: manifest, writer, archive, reader and
//! registry. these test the pack code, not the examples. an example only has
//! to be a dev directory someone could have written
//!
//! the hello examples' modules are built by their `build.py` and gitignored,
//! so a side whose modules aren't built is skipped (and says so) rather than
//! failed

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use runtime_consts::pack::{DEFAULT_CHUNK_SIZE, DEV_MANIFEST_FILE, MAX_CHUNK_SIZE, MIN_CHUNK_SIZE};

use crate::pack::insecure_dev_root::DEV_ROOT_SEED;
use crate::pack::writers::{PackSigner, PackWriter, PackWriterError, certify};
use crate::pack::{AssetHandle, Purpose, Target};
use crate::readers::dev_files::DevFileError;
use crate::registry::{PackFileError, TbpkSource};
use crate::{
    ManifestLoadError, ManifestSource, ManifestValidateError, RuntimePackConfig, TbpkArchive,
};

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/examples/source_to_tbpk")
}

/// every committed example that should load: not the generated or large ones
/// `cargo xtask regen` makes, and not the ones meant to fail
fn examples() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(examples_dir())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join(DEV_MANIFEST_FILE).is_file())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            !name.ends_with("_should_fail")
                && !name.starts_with("many_large")
                && name != "generated"
        })
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 4, "found only {dirs:?}");
    dirs
}

/// a temp file or folder, removed when dropped
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("terobit_examples_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::remove_file(&path);
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

fn name(dir: &Path) -> String {
    dir.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned()
}

/// whether every module this side declares has been built
fn modules_built(manifest: &ManifestSource, target: Target) -> bool {
    manifest
        .modules_for(target)
        .all(|(_, path)| manifest.get_root().join(path).is_file())
}

fn signer() -> PackSigner {
    let key = SigningKey::from_bytes(&[0x33; 32]);
    let cert = certify(
        &SigningKey::from_bytes(&DEV_ROOT_SEED),
        Purpose::Pack,
        key.verifying_key().to_bytes(),
    );
    PackSigner::new(key, cert).unwrap()
}

/// writes `dir`'s `target` pack and returns its path
fn pack(dir: &Path, target: Target, chunk_size: u32, signed: bool, out: &Temp) -> PathBuf {
    let mut writer = PackWriter::new().with_chunk_size(chunk_size).unwrap();
    if signed {
        writer = writer.with_signer(signer());
    }
    writer.load_manifest(&dir.join(DEV_MANIFEST_FILE)).unwrap();
    if let Err(e) = writer.build_tbpk(target) {
        panic!(
            "{} {target:?}: {}",
            name(dir),
            snafu::Report::from_error(&e)
        );
    }
    let path = out
        .0
        .with_extension(format!("{target:?}.{chunk_size}.{signed}.tbpk"));
    writer.write_tbpk_out(&path).unwrap();
    path
}

fn config() -> RuntimePackConfig {
    let mut config = RuntimePackConfig::default();
    config.set_allow_unsigned(true);
    config.set_trust_dev_root(true);
    config
}

/// every file of the pack reads back as the dev directory's bytes, and the
/// dev and archive backends serve the same thing for every handle
fn check_pack(dir: &Path, manifest: &ManifestSource, target: Target, pack: &Path) {
    let archive = match TbpkArchive::open(pack, target, &config()) {
        Ok(archive) => Arc::new(archive),
        Err(e) => panic!(
            "{} {target:?}: {}",
            name(dir),
            snafu::Report::from_error(&e)
        ),
    };
    let expected: Vec<&str> = manifest.paths_for(target).into_iter().collect();
    let files: Vec<&str> = archive
        .manifest()
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(files, expected, "{} {target:?} file list", name(dir));
    for entry in &archive.manifest().files {
        let source = std::fs::read(dir.join(&entry.path)).unwrap();
        assert_eq!(entry.size, source.len() as u64, "`{}` size", entry.path);
        let read = archive.read_file(&entry.path).unwrap();
        assert!(
            read == source,
            "{} `{}` read back different bytes",
            name(dir),
            entry.path
        );
    }

    let dev = TbpkSource::dev(manifest, target);
    let packed = TbpkSource::archive(Arc::clone(&archive));
    for (id, path) in manifest.assets_for(target) {
        let handle: AssetHandle = id.parse().unwrap();
        assert_eq!(dev.resolve(&handle), Some(path.as_str()));
        assert_eq!(packed.resolve(&handle), Some(path.as_str()));
        assert!(
            dev.read(path).unwrap() == packed.read(path).unwrap(),
            "`{path}`"
        );
    }
    assert_eq!(dev.module_handles(), packed.module_handles());
    for handle in packed.module_handles() {
        assert!(dev.read_module(&handle).unwrap() == packed.read_module(&handle).unwrap());
    }
    for dir_path in [
        "", "meshes", "client", "server", "shared", "modules", "nope",
    ] {
        assert_eq!(
            dev.read_directory(dir_path),
            packed.read_directory(dir_path),
            "`{dir_path}`"
        );
        assert_eq!(
            dev.is_directory(dir_path),
            packed.is_directory(dir_path),
            "`{dir_path}`"
        );
    }
}

#[test]
fn every_example_packs_and_reads_back_on_both_sides() {
    let mut checked = 0;
    for dir in examples() {
        let manifest = match ManifestSource::from_path(&dir.join(DEV_MANIFEST_FILE)) {
            Ok(manifest) => manifest,
            Err(e) => panic!("{}: {}", name(&dir), snafu::Report::from_error(&e)),
        };
        for target in [Target::Client, Target::Server] {
            if !modules_built(&manifest, target) {
                eprintln!(
                    "skipping {} {target:?}: its modules aren't built",
                    name(&dir)
                );
                continue;
            }
            let out = Temp::new(&format!("{}_{target:?}", name(&dir)));
            let path = pack(&dir, target, DEFAULT_CHUNK_SIZE, false, &out);
            check_pack(&dir, &manifest, target, &path);
            let _ = std::fs::remove_file(path);
            checked += 1;
        }
    }
    assert!(checked >= 4, "only {checked} example sides were checked");
}

#[test]
fn example_with_many_small_files_reads_back_at_every_chunk_size_and_signed() {
    let dir = examples_dir().join("many_small1");
    let manifest = ManifestSource::from_path(&dir.join(DEV_MANIFEST_FILE)).unwrap();
    for chunk_size in [MIN_CHUNK_SIZE, DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE] {
        for signed in [false, true] {
            let out = Temp::new(&format!("many_small_{chunk_size}_{signed}"));
            let path = pack(&dir, Target::Server, chunk_size, signed, &out);
            check_pack(&dir, &manifest, Target::Server, &path);
            let mut strict = RuntimePackConfig::default();
            strict.set_trust_dev_root(true);
            assert_eq!(
                TbpkArchive::open(&path, Target::Server, &strict).is_ok(),
                signed
            );
            let _ = std::fs::remove_file(path);
        }
    }
}

#[test]
fn packing_the_same_example_twice_gives_the_same_bytes() {
    let dir = examples_dir().join("basic1");
    let out = Temp::new("twice");
    let first = std::fs::read(pack(&dir, Target::Client, DEFAULT_CHUNK_SIZE, true, &out)).unwrap();
    let out2 = Temp::new("twice2");
    let second =
        std::fs::read(pack(&dir, Target::Client, DEFAULT_CHUNK_SIZE, true, &out2)).unwrap();
    assert!(first == second, "the writer isn't deterministic");
}

#[test]
fn example_meant_to_fail_is_rejected_for_its_bad_handle() {
    let path = examples_dir()
        .join("basic1_should_fail")
        .join(DEV_MANIFEST_FILE);
    match ManifestSource::from_path(&path) {
        Err(ManifestLoadError::Invalid { source, .. }) => match *source {
            ManifestValidateError::InvalidHandle { id, .. } => assert_eq!(id, "self:cube.material"),
            other => panic!("{other:?}"),
        },
        other => panic!("expected a validation error, got {:?}", other.err()),
    }
    let mut writer = PackWriter::new();
    assert!(matches!(
        writer.load_manifest(&path),
        Err(PackWriterError::LoadManifest { .. })
    ));
}

#[test]
fn each_side_only_sees_its_own_and_the_shared_assets() {
    let dir = examples_dir().join("basic1");
    let manifest = ManifestSource::from_path(&dir.join(DEV_MANIFEST_FILE)).unwrap();
    let client = TbpkSource::dev(&manifest, Target::Client);
    let server = TbpkSource::dev(&manifest, Target::Server);
    let handle = |s: &str| s.parse::<AssetHandle>().unwrap();
    assert!(client.resolve(&handle("self:car")).is_some());
    assert!(client.resolve(&handle("self:music")).is_none());
    assert!(server.resolve(&handle("self:music")).is_some());
    assert!(server.resolve(&handle("self:car")).is_none());
    for source in [&client, &server] {
        assert!(source.resolve(&handle("self:cube")).is_some());
    }
    assert!(matches!(
        client.read("audio/music.mp3"),
        Err(PackFileError::NotInPack { .. })
    ));
    assert!(matches!(
        server.read("images/car.gif"),
        Err(PackFileError::NotInPack { .. })
    ));
}

/// copies a dev directory, recursively, skipping nothing
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// a copy of basic1 whose `meshes/mesh.obj` is a symlink to a file outside it
#[cfg(unix)]
fn basic1_with_a_symlink(name: &str) -> (Temp, Temp) {
    let dir = Temp::new(name);
    copy_dir(&examples_dir().join("basic1"), &dir.0);
    let secret = Temp::new(&format!("{name}_secret"));
    std::fs::write(&secret.0, b"server private key").unwrap();
    let mesh = dir.0.join("meshes/mesh.obj");
    std::fs::remove_file(&mesh).unwrap();
    std::os::unix::fs::symlink(&secret.0, &mesh).unwrap();
    (dir, secret)
}

#[cfg(unix)]
#[test]
fn writer_refuses_a_dev_directory_with_a_symlink() {
    let (dir, _secret) = basic1_with_a_symlink("symlink_writer");
    let mut writer = PackWriter::new();
    writer
        .load_manifest(&dir.0.join(DEV_MANIFEST_FILE))
        .unwrap();
    let err = writer.build_tbpk(Target::Client).err();
    let report = err
        .as_ref()
        .map_or_default(|e| snafu::Report::from_error(e).to_string());
    assert!(report.contains("symlink"), "{report}");
    assert!(!report.contains("server private key"));
}

#[cfg(unix)]
#[test]
fn dev_mode_refuses_to_serve_a_symlinked_file() {
    let (dir, _secret) = basic1_with_a_symlink("symlink_dev");
    let manifest = ManifestSource::from_path(&dir.0.join(DEV_MANIFEST_FILE)).unwrap();
    let source = TbpkSource::dev(&manifest, Target::Client);
    match source.read("meshes/mesh.obj") {
        Err(PackFileError::ReadDev { source, .. })
            if matches!(*source, DevFileError::Symlink { .. }) => {}
        other => panic!("{other:?}"),
    }
    // the other files still read
    assert!(source.read("meshes/mesh.mtl").is_ok());
}

#[cfg(unix)]
#[test]
fn writer_refuses_a_symlinked_module() {
    let dir = Temp::new("symlink_module");
    std::fs::create_dir_all(dir.0.join("modules")).unwrap();
    let real = Temp::new("symlink_module_real.wasm");
    std::fs::write(&real.0, b"\0asm\x01\0\0\0").unwrap();
    std::os::unix::fs::symlink(&real.0, dir.0.join("modules/main.wasm")).unwrap();
    std::fs::write(
        dir.0.join(DEV_MANIFEST_FILE),
        "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[client.modules]\n\"self:main\" = \"modules/main.wasm\"\n",
    )
    .unwrap();
    let mut writer = PackWriter::new();
    writer
        .load_manifest(&dir.0.join(DEV_MANIFEST_FILE))
        .unwrap();
    assert!(matches!(
        writer.build_tbpk(Target::Client),
        Err(PackWriterError::ReadModule { source, .. })
            if matches!(*source, DevFileError::Symlink { .. })
    ));
}

#[test]
fn a_file_missing_from_the_dev_directory_fails_the_pack_clearly() {
    let dir = Temp::new("missing_file");
    copy_dir(&examples_dir().join("basic1"), &dir.0);
    std::fs::remove_file(dir.0.join("meshes/mesh.mtl")).unwrap();
    let mut writer = PackWriter::new();
    writer
        .load_manifest(&dir.0.join(DEV_MANIFEST_FILE))
        .unwrap();
    let report = writer
        .build_tbpk(Target::Client)
        .err()
        .map_or_default(|e| snafu::Report::from_error(&e).to_string());
    assert!(report.contains("meshes/mesh.mtl"), "{report}");
}

#[test]
fn a_directory_where_a_file_should_be_fails_the_pack() {
    let dir = Temp::new("dir_as_file");
    copy_dir(&examples_dir().join("basic1"), &dir.0);
    let mtl = dir.0.join("meshes/mesh.mtl");
    std::fs::remove_file(&mtl).unwrap();
    std::fs::create_dir(&mtl).unwrap();
    let mut writer = PackWriter::new();
    writer
        .load_manifest(&dir.0.join(DEV_MANIFEST_FILE))
        .unwrap();
    assert!(writer.build_tbpk(Target::Client).is_err());
}

#[test]
fn a_file_that_changes_size_while_packing_is_caught_or_packed_whole() {
    // the writer reads sizes first and the bytes later. a file that grows
    // between them must not produce a pack whose index disagrees with its
    // manifest: either the build fails, or the pack reads back consistently
    let dir = Temp::new("grows");
    copy_dir(&examples_dir().join("basic1"), &dir.0);
    let mut writer = PackWriter::new();
    writer
        .load_manifest(&dir.0.join(DEV_MANIFEST_FILE))
        .unwrap();
    std::fs::write(dir.0.join("meshes/mesh.mtl"), vec![b'x'; 10_000]).unwrap();
    if writer.build_tbpk(Target::Client).is_ok() {
        let out = Temp::new("grows.tbpk");
        writer.write_tbpk_out(&out.0).unwrap();
        let archive = TbpkArchive::open(&out.0, Target::Client, &config()).unwrap();
        for entry in &archive.manifest().files {
            assert_eq!(
                archive.read_file(&entry.path).unwrap().len() as u64,
                entry.size
            );
        }
    }
}
