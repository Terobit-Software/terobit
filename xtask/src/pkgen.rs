//! `cargo xtask pkgen`: builds `.tbpk` packs from a dev directory. it stands in
//! for the editor's publish step until the editor exists. each target's modules
//! are built first, see [`crate::modules`]

use std::fmt;
use std::num::ParseIntError;
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use runtime_assets::pack::Target;
use runtime_assets::pack::writers::{KeyFileError, PackWriter, PackWriterError, load_pack_signer};
use runtime_consts::pack::{
    DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE, MIN_CHUNK_SIZE, ZSTD_LEVEL, is_valid_chunk_size,
};
use runtime_consts::paths::TBPK_GENERATOR_OUT;
use snafu::{Report, ResultExt, Snafu, ensure};
use tracing::{debug, error, info, warn};

use crate::modules::{self, ModuleError};

#[derive(Debug, Args)]
pub struct PkgenArgs {
    /// The dev directory's manifest.toml, asset paths are relative to its
    /// folder
    #[arg(long)]
    pub manifest: PathBuf,

    /// Folder the packs are written to, created if missing
    #[arg(long, default_value = TBPK_GENERATOR_OUT)]
    pub out: PathBuf,

    /// Which packs to build
    #[arg(long, value_enum, default_value_t = TargetArg::Both)]
    pub target: TargetArg,

    /// Zstd level chunks are compressed at, or `none` to store them
    /// uncompressed. Any other level than the default changes chunk bytes and
    /// hashes, so only use it to test speed and size
    #[arg(long, value_parser = parse_zstd_level, default_value_t = ZstdLevel(Some(ZSTD_LEVEL)))]
    pub zstd_level: ZstdLevel,

    /// Chunk size in bytes: a power of two from 65536 (64 KiB) to 16777216
    /// (16 MiB). Any other size than the default changes chunk bytes and
    /// hashes, so only use it to test
    #[arg(long, value_parser = parse_chunk_size, default_value_t = DEFAULT_CHUNK_SIZE)]
    pub chunk_size: u32,

    /// Pass `--final` to each module's build.py
    #[arg(long = "final")]
    pub r#final: bool,

    /// Signing key file (a raw 32 byte ed25519 seed) to sign the packs with.
    /// Needs `--certificate`. Without both, packs are written unsigned
    #[arg(long, requires = "certificate")]
    pub signing_key: Option<PathBuf>,

    /// The signing key's certificate file (a postcard encoded `Certificate`),
    /// as `cargo xtask keygen` writes. Needs `--signing-key`
    #[arg(long, requires = "signing_key")]
    pub certificate: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum TargetArg {
    Client,
    Server,
    Both,
}

impl TargetArg {
    const fn targets(self) -> &'static [Target] {
        match self {
            Self::Client => &[Target::Client],
            Self::Server => &[Target::Server],
            Self::Both => &[Target::Client, Target::Server],
        }
    }
}

/// `--zstd-level`, `None` is no compression
#[derive(Clone, Copy, Debug)]
pub struct ZstdLevel(pub Option<i32>);

impl fmt::Display for ZstdLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(level) => write!(f, "{level}"),
            None => f.write_str("none"),
        }
    }
}

fn parse_zstd_level(value: &str) -> Result<ZstdLevel, ParseIntError> {
    if value == "none" {
        return Ok(ZstdLevel(None));
    }
    value.parse().map(|level| ZstdLevel(Some(level)))
}

/// a `--chunk-size` readers wouldn't accept
#[derive(Debug, Snafu)]
pub enum ChunkSizeArgError {
    /// `value` isn't a chunk size in bytes
    #[snafu(display("`{value}` isn't a chunk size in bytes"))]
    NotANumber {
        /// the rejected value
        value: String,
        /// the error underneath
        source: ParseIntError,
    },

    /// `size` isn't a power of two from `MIN_CHUNK_SIZE` to `MAX_CHUNK_SIZE`,
    /// readers would reject the pack
    #[snafu(display(
        "{size} isn't a power of two from {MIN_CHUNK_SIZE} to {MAX_CHUNK_SIZE}, readers would reject the pack"
    ))]
    OutOfRange {
        /// size in bytes
        size: u32,
    },
}

/// `--chunk-size`: a number readers accept, see `is_valid_chunk_size`
fn parse_chunk_size(value: &str) -> Result<u32, ChunkSizeArgError> {
    let size: u32 = value.parse().context(NotANumberSnafu { value })?;
    ensure!(is_valid_chunk_size(size), OutOfRangeSnafu { size });
    Ok(size)
}

/// pack generation stopped or one of the targets failed
#[derive(Debug, Snafu)]
pub enum PkgenError {
    /// failed to set up the pack writer
    #[snafu(display("failed to set up the pack writer"))]
    SetupWriter {
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// failed to load the signing key and certificate
    #[snafu(display("failed to load the signing key and certificate"))]
    LoadSigner {
        /// the error underneath
        source: KeyFileError,
    },

    /// failed to load manifest `path`
    #[snafu(display("failed to load manifest `{}`", path.display()))]
    LoadManifest {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// failed to create the output folder `path`
    #[snafu(display("failed to create the output folder `{}`", path.display()))]
    CreateOutDir {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to name the packs from the loaded manifest
    #[snafu(display("failed to name the packs from the loaded manifest"))]
    NamePacks {
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// failed to read the loaded manifest to build the `target` modules
    #[snafu(display("failed to read the loaded manifest to build the {target:?} modules"))]
    ModulesManifest {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// failed to build the `target` modules
    #[snafu(display("failed to build the {target:?} modules"))]
    BuildModules {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        source: ModuleError,
    },

    /// failed to build the `target` pack
    #[snafu(display("failed to build the {target:?} pack"))]
    BuildPack {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// failed to write the `target` pack to `path`
    #[snafu(display("failed to write the {target:?} pack to `{}`", path.display()))]
    WritePack {
        /// the side, client or server, being read or built
        target: Target,
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(PackWriterError, Box::new)))]
        source: Box<PackWriterError>,
    },

    /// `failed` of `total` targets failed (`failed`), see the errors above for
    /// why
    #[snafu(display(
        "{} of {total} targets failed ({failed:?}), see the errors above for why",
        failed.len()
    ))]
    TargetsFailed {
        /// what failed
        failed: Vec<Target>,
        /// how many files there are
        total: usize,
    },
}

/// a failed target is logged and doesn't stop the other, the error only says
/// which failed. returns the written packs' paths, in the order of
/// `args.target`
#[tracing::instrument(skip_all, fields(manifest = %args.manifest.display(), r#final = args.r#final))]
pub fn run(args: &PkgenArgs) -> Result<Vec<PathBuf>, PkgenError> {
    let targets = args.target.targets();
    debug!("Output folder: {}", args.out.display());
    debug!("Targets: {targets:?}");
    debug!("Zstd level: {}", args.zstd_level);
    let start = std::time::Instant::now();

    let mut writer = PackWriter::new()
        .with_zstd_level(args.zstd_level.0)
        .context(SetupWriterSnafu)?
        .with_chunk_size(args.chunk_size)
        .context(SetupWriterSnafu)?;
    if let (Some(key), Some(cert)) = (&args.signing_key, &args.certificate) {
        info!(
            "Signing with key `{}` and certificate `{}`",
            key.display(),
            cert.display()
        );
        writer = writer.with_signer(load_pack_signer(key, cert).context(LoadSignerSnafu)?);
    } else {
        warn!(
            "No --signing-key and --certificate given, writing unsigned packs. Only dev builds in --dev mode load them"
        );
    }
    writer
        .load_manifest(&args.manifest)
        .context(LoadManifestSnafu {
            path: &args.manifest,
        })?;

    std::fs::create_dir_all(&args.out).context(CreateOutDirSnafu { path: &args.out })?;

    // `<realm_id>-<pack_version>.<target>.tbpk`, as suggested in the tbpk doc
    let source = writer.get_manifest_source().context(NamePacksSnafu)?;
    let stem = format!("{}-{}", source.get_realm_id(), source.get_pack_version());
    debug!("Packs will be named {stem}.<target>.tbpk");

    let mut failed = Vec::new();
    let mut written = Vec::new();
    for &target in targets {
        let target_start = std::time::Instant::now();
        debug!("Generating {target:?} pack");
        let path = args.out.join(format!("{stem}.{}.tbpk", side_name(target)));
        if let Err(e) = write_pack(&mut writer, target, &path, args.r#final) {
            error!(
                "Skipping the {target:?} pack after {:?}: {}",
                target_start.elapsed(),
                Report::from_error(&e)
            );
            failed.push(target);
            continue;
        }
        debug!(
            "Generated {target:?} pack at {} in {:?}",
            path.display(),
            target_start.elapsed()
        );
        written.push(path);
    }

    ensure!(
        failed.is_empty(),
        TargetsFailedSnafu {
            failed,
            total: targets.len()
        }
    );
    info!("Generated all packs in {:?}", start.elapsed());
    Ok(written)
}

fn write_pack(
    writer: &mut PackWriter,
    target: Target,
    path: &Path,
    is_final: bool,
) -> Result<(), PkgenError> {
    let source = writer
        .get_manifest_source()
        .context(ModulesManifestSnafu { target })?;
    modules::build_side(source, target, is_final).context(BuildModulesSnafu { target })?;
    writer
        .build_tbpk(target)
        .context(BuildPackSnafu { target })?;
    writer
        .write_tbpk_out(path)
        .context(WritePackSnafu { target, path })
}

const fn side_name(target: Target) -> &'static str {
    match target {
        Target::Client => "client",
        Target::Server => "server",
    }
}

#[cfg(test)]
mod fn_tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: PkgenArgs,
    }

    fn parse(args: &[&str]) -> Option<PkgenArgs> {
        TestCli::try_parse_from(std::iter::once("pkgen").chain(args.iter().copied()))
            .ok()
            .map(|cli| cli.args)
    }

    #[test]
    fn defaults() {
        let args = parse(&["--manifest", "m.toml"]).unwrap();
        assert_eq!(args.out, Path::new(TBPK_GENERATOR_OUT));
        assert!(matches!(args.target, TargetArg::Both));
        assert_eq!(args.zstd_level.0, Some(ZSTD_LEVEL));
        assert!(!args.r#final);
        assert!(args.signing_key.is_none() && args.certificate.is_none());
    }

    #[test]
    fn signing_key_and_certificate_come_together() {
        let args = parse(&[
            "--manifest",
            "m",
            "--signing-key",
            "k.seed",
            "--certificate",
            "k.cert",
        ])
        .unwrap();
        assert_eq!(args.signing_key.as_deref(), Some(Path::new("k.seed")));
        assert_eq!(args.certificate.as_deref(), Some(Path::new("k.cert")));
        assert!(parse(&["--manifest", "m", "--signing-key", "k.seed"]).is_none());
        assert!(parse(&["--manifest", "m", "--certificate", "k.cert"]).is_none());
    }

    #[test]
    fn chunk_size_must_be_one_readers_accept() {
        assert_eq!(
            parse(&["--manifest", "m"]).unwrap().chunk_size,
            DEFAULT_CHUNK_SIZE
        );
        for ok in [MIN_CHUNK_SIZE, DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE] {
            let size = ok.to_string();
            let args = parse(&["--manifest", "m", "--chunk-size", &size]).unwrap();
            assert_eq!(args.chunk_size, ok);
        }
        for bad in [
            "0",
            "1",
            "65535",
            "98304",
            "32768",
            "33554432",
            "-1",
            "1MiB",
            "4294967296",
        ] {
            assert!(
                parse(&["--manifest", "m", "--chunk-size", bad]).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn zstd_level_none_and_number() {
        let args = parse(&["--manifest", "m", "--zstd-level", "none"]).unwrap();
        assert_eq!(args.zstd_level.0, None);
        let args = parse(&["--manifest", "m", "--zstd-level", "19"]).unwrap();
        assert_eq!(args.zstd_level.0, Some(19));
    }

    /// pkgen and keygen run for real, then the packs opened with the real
    /// reader
    mod signing {
        use runtime_assets::pack::insecure_dev_root::DEV_ROOT_PUBLIC_KEY;
        use runtime_assets::pack::key_id;
        use runtime_assets::{PackReadError, RuntimePackConfig, TbpkArchive};

        use super::*;
        use crate::keygen::{self, KeygenArgs, PurposeArg};

        fn basic1() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests/examples/source_to_tbpk/basic1/manifest.toml")
        }

        /// a fresh folder in the temp dir, removed when dropped
        struct TempDir(PathBuf);

        impl TempDir {
            fn new(name: &str) -> Self {
                let path = std::env::temp_dir()
                    .join(format!("terobit_pkgen_{}_{name}", std::process::id()));
                let _ = std::fs::remove_dir_all(&path);
                Self(path)
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn pkgen(out: &Path, keys: Option<(PathBuf, PathBuf)>) -> Result<PathBuf, PkgenError> {
            pkgen_at(out, keys, DEFAULT_CHUNK_SIZE)
        }

        fn pkgen_at(
            out: &Path,
            keys: Option<(PathBuf, PathBuf)>,
            chunk_size: u32,
        ) -> Result<PathBuf, PkgenError> {
            let (signing_key, certificate) = keys.unzip();
            let args = PkgenArgs {
                manifest: basic1(),
                out: out.to_path_buf(),
                target: TargetArg::Client,
                zstd_level: ZstdLevel(Some(ZSTD_LEVEL)),
                chunk_size,
                r#final: false,
                signing_key,
                certificate,
            };
            run(&args).map(|packs| packs.into_iter().next().unwrap())
        }

        fn keygen(out: &Path, purpose: PurposeArg) -> (PathBuf, PathBuf) {
            let files = keygen::run(&KeygenArgs {
                purpose,
                out: out.to_path_buf(),
                name: None,
                root: None,
                uncertified: false,
            })
            .unwrap();
            (files.seed, files.certificate)
        }

        /// `--dev`'s config: the dev root trusted, unsigned packs allowed
        /// only if `allow_unsigned`
        fn dev_config(allow_unsigned: bool) -> RuntimePackConfig {
            let mut config = RuntimePackConfig::default();
            config.set_trust_dev_root(true);
            config.set_allow_unsigned(allow_unsigned);
            config
        }

        #[test]
        fn without_keys_writes_an_unsigned_pack() {
            let dir = TempDir::new("unsigned");
            let pack = pkgen(&dir.0, None).unwrap();
            let archive = TbpkArchive::open(&pack, Target::Client, &dev_config(true)).unwrap();
            assert!(archive.signature().is_none());
            assert!(matches!(
                TbpkArchive::open(&pack, Target::Client, &dev_config(false)),
                Err(PackReadError::UnsignedNotAllowed)
            ));
        }

        #[test]
        fn with_keys_writes_a_pack_signed_under_the_dev_root() {
            let dir = TempDir::new("signed");
            let keys = keygen(&dir.0.join("keys"), PurposeArg::Pack);
            let pack = pkgen(&dir.0.join("packs"), Some(keys)).unwrap();

            let archive = match TbpkArchive::open(&pack, Target::Client, &dev_config(false)) {
                Ok(archive) => archive,
                Err(e) => panic!("{}", Report::from_error(&e)),
            };
            let signature = archive.signature().unwrap();
            assert_eq!(
                signature.cert().root_key_id(),
                &key_id(&DEV_ROOT_PUBLIC_KEY)
            );
            let mesh = archive.read_file("meshes/mesh.obj").unwrap();
            let expected =
                std::fs::read(basic1().parent().unwrap().join("meshes/mesh.obj")).unwrap();
            assert_eq!(mesh, expected);

            // the default config doesn't trust the dev root
            assert!(
                TbpkArchive::open(&pack, Target::Client, &RuntimePackConfig::default()).is_err()
            );
        }

        /// every file reads back byte for byte at the smallest, default and
        /// largest chunk size, and the index records the size asked for
        #[test]
        fn writes_and_reads_at_every_chunk_size_bound() {
            let root = basic1().parent().unwrap().to_path_buf();
            for chunk_size in [MIN_CHUNK_SIZE, DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE] {
                let dir = TempDir::new(&format!("chunk_{chunk_size}"));
                let pack = pkgen_at(&dir.0, None, chunk_size).unwrap();
                let archive = TbpkArchive::open(&pack, Target::Client, &dev_config(true)).unwrap();
                assert_eq!(archive.index().chunk_size, chunk_size);
                for entry in &archive.manifest().files {
                    let bytes = archive.read_file(&entry.path).unwrap();
                    assert_eq!(bytes.len() as u64, entry.size);
                    assert!(
                        bytes == std::fs::read(root.join(&entry.path)).unwrap(),
                        "{chunk_size}: `{}`",
                        entry.path
                    );
                }
            }
        }

        #[test]
        fn license_key_cant_sign_packs() {
            let dir = TempDir::new("license");
            let keys = keygen(&dir.0.join("keys"), PurposeArg::License);
            let err = pkgen(&dir.0.join("packs"), Some(keys)).err();
            assert!(
                matches!(err, Some(PkgenError::LoadSigner { .. })),
                "{err:?}"
            );
            assert!(!dir.0.join("packs").exists(), "nothing should be written");
        }

        #[test]
        fn out_that_is_a_file_fails_cleanly() {
            let dir = TempDir::new("out_file");
            std::fs::create_dir_all(&dir.0).unwrap();
            let file = dir.0.join("not_a_dir");
            std::fs::write(&file, b"x").unwrap();
            assert!(matches!(
                pkgen(&file, None),
                Err(PkgenError::CreateOutDir { .. })
            ));
        }

        #[test]
        fn a_missing_manifest_fails_cleanly() {
            let dir = TempDir::new("no_manifest");
            let args = PkgenArgs {
                manifest: dir.0.join("manifest.toml"),
                out: dir.0.join("out"),
                target: TargetArg::Both,
                zstd_level: ZstdLevel(Some(ZSTD_LEVEL)),
                chunk_size: DEFAULT_CHUNK_SIZE,
                r#final: false,
                signing_key: None,
                certificate: None,
            };
            assert!(matches!(run(&args), Err(PkgenError::LoadManifest { .. })));
        }

        #[cfg(unix)]
        #[test]
        fn a_symlink_in_the_dev_directory_fails_every_target() {
            let dir = TempDir::new("symlink_src");
            std::fs::create_dir_all(dir.0.join("src/meshes")).unwrap();
            std::fs::write(dir.0.join("secret"), b"not for packing").unwrap();
            std::os::unix::fs::symlink(dir.0.join("secret"), dir.0.join("src/meshes/a.obj"))
                .unwrap();
            std::fs::write(
                dir.0.join("src/manifest.toml"),
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[assets]\n\"self:a\" = \"meshes/a.obj\"\n",
            )
            .unwrap();
            let args = PkgenArgs {
                manifest: dir.0.join("src/manifest.toml"),
                out: dir.0.join("out"),
                target: TargetArg::Both,
                zstd_level: ZstdLevel(Some(ZSTD_LEVEL)),
                chunk_size: DEFAULT_CHUNK_SIZE,
                r#final: false,
                signing_key: None,
                certificate: None,
            };
            match run(&args) {
                Err(PkgenError::TargetsFailed { failed, total }) => {
                    assert_eq!((failed.len(), total), (2, 2));
                }
                other => panic!("{other:?}"),
            }
            assert!(!dir.0.join("out/1-1.client.tbpk").exists());
        }

        #[test]
        fn missing_key_file_fails_before_writing() {
            let dir = TempDir::new("missing");
            let keys = (dir.0.join("nope.seed"), dir.0.join("nope.cert"));
            let err = pkgen(&dir.0.join("packs"), Some(keys)).err();
            assert!(
                matches!(err, Some(PkgenError::LoadSigner { .. })),
                "{err:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_flags() {
        assert!(parse(&[]).is_none());
        assert!(parse(&["--manifest", "m", "--target", "both2"]).is_none());
        assert!(parse(&["--manifest", "m", "--zstd-level", "max"]).is_none());
    }
}
