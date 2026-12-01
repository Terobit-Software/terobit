//! `cargo xtask keygen`: makes a DEV signing key and certifies it with the
//! insecure dev root, for signing test packs (`cargo xtask pkgen
//! --signing-key ... --certificate ...`). only `--dev` runs of dev builds
//! trust what it certifies
//!
//! it never certifies with any other root: real signing keys are certified
//! offline with the real root key, which never touches a networked machine
//! (docs/formats/common/INTEGRITY.md#keys). seeds are never printed or logged

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use ed25519_dalek::SigningKey;
use runtime_assets::pack::insecure_dev_root::{DEV_ROOT_PUBLIC_KEY, DEV_ROOT_SEED};
use runtime_assets::pack::writers::{KeyFileError, certify, encode_certificate, read_signing_key};
use runtime_assets::pack::{Purpose, key_id};
use runtime_consts::paths::DEV_KEYS_OUT;
use snafu::{IntoError, ResultExt, Snafu, ensure};
use tracing::{info, warn};

#[derive(Debug, Args)]
pub struct KeygenArgs {
    /// What the new key may sign
    #[arg(long, value_enum, default_value_t = PurposeArg::Pack)]
    pub purpose: PurposeArg,

    /// Folder the key files are written to, created if missing
    #[arg(long, default_value = DEV_KEYS_OUT)]
    pub out: PathBuf,

    /// File name for the key files, without an extension. Defaults to
    /// `dev_pack` or `dev_license`
    #[arg(long)]
    pub name: Option<String>,

    /// Root seed file to certify with. Only the insecure dev root is ever
    /// accepted, this exists so a wrong root is refused loudly instead of
    /// used. Defaults to the dev root
    #[arg(long, conflicts_with = "uncertified")]
    pub root: Option<PathBuf>,

    /// Make a real signing key with no certificate: writes `<name>.seed` and
    /// `<name>.pub` (its public half, for `cargo x root certify` on the
    /// offline machine). Defaults the name to `pack_signing` or
    /// `license_signing`
    #[arg(long)]
    pub uncertified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum PurposeArg {
    Pack,
    License,
}

impl From<PurposeArg> for Purpose {
    fn from(purpose: PurposeArg) -> Self {
        match purpose {
            PurposeArg::Pack => Self::Pack,
            PurposeArg::License => Self::License,
        }
    }
}

/// the files a keygen run wrote
#[derive(Debug)]
pub struct KeyFiles {
    /// the raw 32 byte seed, owner only on unix
    pub seed: PathBuf,
    /// the postcard encoded certificate
    pub certificate: PathBuf,
}

#[derive(Debug, Snafu)]
pub enum KeygenError {
    /// failed to read root key `path`
    #[snafu(display("failed to read root key `{}`", path.display()))]
    ReadRoot {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: KeyFileError,
    },

    /// `path` isn't the insecure dev root (its key id is `key_id`). keygen only
    /// ever certifies with the dev root; real signing keys are certified
    /// offline with the real root key, never by this tool
    #[snafu(display(
        "`{}` isn't the insecure dev root (its key id is {key_id}). keygen only ever certifies with the dev root; real signing keys are certified offline with the real root key, never by this tool",
        path.display()
    ))]
    RootNotDev {
        /// the path involved
        path: PathBuf,
        /// the key's id
        key_id: String,
    },

    /// key name `name` must be a plain file name, with no path separators
    #[snafu(display("key name `{name}` must be a plain file name, with no path separators"))]
    BadName {
        /// the name involved
        name: String,
    },

    /// failed to generate a random seed
    #[snafu(display("failed to generate a random seed"))]
    Random {
        /// the error underneath
        source: getrandom::Error,
    },

    /// failed to create the output folder `path`
    #[snafu(display("failed to create the output folder `{}`", path.display()))]
    CreateOutDir {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `path` already exists, keygen never overwrites a key. pick another
    /// --name or delete it
    #[snafu(display(
        "`{}` already exists, keygen never overwrites a key. pick another --name or delete it",
        path.display()
    ))]
    Exists {
        /// the path involved
        path: PathBuf,
    },

    /// failed to write `path`
    #[snafu(display("failed to write `{}`", path.display()))]
    WriteFile {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to encode the certificate
    #[snafu(display("failed to encode the certificate"))]
    Encode {
        /// the error underneath
        source: KeyFileError,
    },
}

/// the files a `--uncertified` keygen run wrote
#[derive(Debug)]
pub struct UncertifiedFiles {
    /// the raw 32 byte seed, owner only on unix
    pub seed: PathBuf,
    /// the public half as 64 hex characters
    pub public: PathBuf,
}

/// makes a real signing key with no certificate, and writes `<name>.seed` and
/// `<name>.pub` into `args.out`. the `.pub` is what goes to the offline
/// machine for `cargo x root certify`
#[tracing::instrument(skip_all, fields(purpose = ?args.purpose, out = %args.out.display()))]
pub fn run_uncertified(args: &KeygenArgs) -> Result<UncertifiedFiles, KeygenError> {
    let purpose = Purpose::from(args.purpose);
    let name = args.name.as_ref().map_or_else(
        || match purpose {
            Purpose::Pack => "pack_signing".to_owned(),
            Purpose::License => "license_signing".to_owned(),
        },
        std::clone::Clone::clone,
    );
    ensure!(
        !name.is_empty() && Path::new(&name).file_name() == Some(name.as_ref()),
        BadNameSnafu { name }
    );
    let seed_path = args.out.join(format!("{name}.seed"));
    let pub_path = args.out.join(format!("{name}.pub"));
    for path in [&seed_path, &pub_path] {
        ensure!(!path.exists(), ExistsSnafu { path });
    }

    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).context(RandomSnafu)?;
    let key = SigningKey::from_bytes(&seed);
    seed.fill(0);
    let public = key.verifying_key().to_bytes();

    std::fs::create_dir_all(&args.out).context(CreateOutDirSnafu { path: &args.out })?;
    write_new(&seed_path, &key.to_bytes())?;
    if let Err(e) = write_new(&pub_path, format!("{}\n", hex(&public)).as_bytes()) {
        let _ = std::fs::remove_file(&seed_path);
        return Err(e);
    }
    let files = UncertifiedFiles {
        seed: seed_path,
        public: pub_path,
    };
    info!(
        "Wrote an uncertified {purpose:?} signing key, key id {}: seed `{}` (keep it private), public half `{}`. Certify the .pub with `cargo x root certify` on the offline machine",
        hex(&key_id(&public)),
        files.seed.display(),
        files.public.display()
    );
    Ok(files)
}

/// makes a key, certifies it with the dev root, and writes `<name>.seed` and
/// `<name>.cert` into `args.out`
#[tracing::instrument(skip_all, fields(purpose = ?args.purpose, out = %args.out.display()))]
pub fn run(args: &KeygenArgs) -> Result<KeyFiles, KeygenError> {
    let root = match &args.root {
        Some(path) => {
            let root = read_signing_key(path).context(ReadRootSnafu { path })?;
            let public = root.verifying_key().to_bytes();
            ensure!(
                public == DEV_ROOT_PUBLIC_KEY,
                RootNotDevSnafu {
                    path,
                    key_id: hex(&key_id(&public))
                }
            );
            root
        }
        None => SigningKey::from_bytes(&DEV_ROOT_SEED),
    };
    warn!(
        "Certifying with the INSECURE dev root, whose seed is public. Only --dev runs of dev builds trust this key"
    );

    let purpose = Purpose::from(args.purpose);
    let name = args.name.as_ref().map_or_else(
        || match purpose {
            Purpose::Pack => "dev_pack".to_owned(),
            Purpose::License => "dev_license".to_owned(),
        },
        std::clone::Clone::clone,
    );
    ensure!(
        !name.is_empty() && Path::new(&name).file_name() == Some(name.as_ref()),
        BadNameSnafu { name }
    );
    let seed_path = args.out.join(format!("{name}.seed"));
    let cert_path = args.out.join(format!("{name}.cert"));
    for path in [&seed_path, &cert_path] {
        ensure!(!path.exists(), ExistsSnafu { path });
    }

    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).context(RandomSnafu)?;
    let key = SigningKey::from_bytes(&seed);
    seed.fill(0);
    let public = key.verifying_key().to_bytes();
    let cert = certify(&root, purpose, public);
    let cert_bytes = encode_certificate(&cert).context(EncodeSnafu)?;

    std::fs::create_dir_all(&args.out).context(CreateOutDirSnafu { path: &args.out })?;
    write_new(&seed_path, &key.to_bytes())?;
    if let Err(e) = write_new(&cert_path, &cert_bytes) {
        // don't leave a key without its certificate
        let _ = std::fs::remove_file(&seed_path);
        return Err(e);
    }

    let files = KeyFiles {
        seed: seed_path,
        certificate: cert_path,
    };
    info!(
        "Wrote a {purpose:?} signing key, key id {}, certified by the dev root: seed `{}` (keep it private), certificate `{}`",
        hex(&key_id(&public)),
        files.seed.display(),
        files.certificate.display()
    );
    Ok(files)
}

/// writes `bytes` to a file that mustn't exist yet, readable and writable by
/// its owner only on unix
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), KeygenError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file: File = options.open(path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::AlreadyExists {
            ExistsSnafu { path }.build()
        } else {
            WriteFileSnafu { path }.into_error(source)
        }
    })?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .context(WriteFileSnafu { path })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

#[cfg(test)]
mod fn_tests {
    use clap::Parser;
    use runtime_assets::pack::writers::{read_certificate, read_signing_key};

    use super::*;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: KeygenArgs,
    }

    fn parse(args: &[&str]) -> Option<KeygenArgs> {
        TestCli::try_parse_from(std::iter::once("keygen").chain(args.iter().copied()))
            .ok()
            .map(|cli| cli.args)
    }

    /// a fresh folder in the temp dir, removed when dropped
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("terobit_xtask_{}_{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(out: &Path, purpose: PurposeArg, root: Option<PathBuf>) -> KeygenArgs {
        KeygenArgs {
            purpose,
            out: out.to_path_buf(),
            name: None,
            root,
            uncertified: false,
        }
    }

    #[test]
    fn defaults() {
        let args = parse(&[]).unwrap();
        assert!(matches!(args.purpose, PurposeArg::Pack));
        assert_eq!(args.out, Path::new(DEV_KEYS_OUT));
        assert!(args.name.is_none() && args.root.is_none() && !args.uncertified);
        assert!(parse(&["--purpose", "root"]).is_none());
        assert!(parse(&["--uncertified", "--root", "x"]).is_none());
    }

    #[test]
    fn uncertified_writes_a_seed_and_its_public_half() {
        let dir = TempDir::new("keygen_uncertified");
        let mut a = args(&dir.0, PurposeArg::Pack, None);
        a.uncertified = true;
        let files = run_uncertified(&a).unwrap();
        assert_eq!(files.seed, dir.0.join("pack_signing.seed"));
        assert_eq!(files.public, dir.0.join("pack_signing.pub"));
        let key = read_signing_key(&files.seed).unwrap();
        let text = std::fs::read_to_string(&files.public).unwrap();
        assert_eq!(text.trim(), hex(key.verifying_key().as_bytes()));
        // no certificate, and never overwritten
        assert!(!dir.0.join("pack_signing.cert").exists());
        assert!(matches!(
            run_uncertified(&a),
            Err(KeygenError::Exists { .. })
        ));
    }

    #[test]
    fn writes_a_dev_certified_pack_key() {
        let dir = TempDir::new("keygen_pack");
        let files = run(&args(&dir.0, PurposeArg::Pack, None)).unwrap();
        assert_eq!(files.seed, dir.0.join("dev_pack.seed"));
        assert_eq!(std::fs::metadata(&files.seed).unwrap().len(), 32);

        let key = read_signing_key(&files.seed).unwrap();
        let cert = read_certificate(&files.certificate).unwrap();
        assert_eq!(cert.purpose(), Purpose::Pack);
        assert_eq!(cert.public_key(), key.verifying_key().as_bytes());
        assert_eq!(cert.root_key_id(), &key_id(&DEV_ROOT_PUBLIC_KEY));
        // signed by the dev root over what INTEGRITY.md says
        let root = ed25519_dalek::VerifyingKey::from_bytes(&DEV_ROOT_PUBLIC_KEY).unwrap();
        let digest = runtime_assets::pack::cert_digest(cert.purpose(), cert.public_key());
        assert!(
            root.verify_strict(
                &digest,
                &ed25519_dalek::Signature::from_bytes(cert.root_signature())
            )
            .is_ok()
        );
    }

    #[test]
    fn writes_a_license_key() {
        let dir = TempDir::new("keygen_license");
        let files = run(&args(&dir.0, PurposeArg::License, None)).unwrap();
        assert_eq!(files.seed, dir.0.join("dev_license.seed"));
        let cert = read_certificate(&files.certificate).unwrap();
        assert_eq!(cert.purpose(), Purpose::License);
    }

    #[test]
    fn every_run_makes_a_new_key() {
        let dir = TempDir::new("keygen_new");
        let mut a = args(&dir.0, PurposeArg::Pack, None);
        a.name = Some("a".into());
        let a = run(&a).unwrap();
        let mut b = args(&dir.0, PurposeArg::Pack, None);
        b.name = Some("b".into());
        let b = run(&b).unwrap();
        assert_ne!(
            std::fs::read(a.seed).unwrap(),
            std::fs::read(b.seed).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn key_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("keygen_mode");
        let files = run(&args(&dir.0, PurposeArg::Pack, None)).unwrap();
        for path in [files.seed, files.certificate] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", path.display());
        }
    }

    #[test]
    fn refuses_a_root_that_isnt_the_dev_root() {
        let dir = TempDir::new("keygen_root");
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.join("other_root.seed");
        std::fs::write(&root, [42u8; 32]).unwrap();
        let err = run(&args(&dir.0, PurposeArg::Pack, Some(root))).err();
        assert!(
            matches!(err, Some(KeygenError::RootNotDev { .. })),
            "{err:?}"
        );
        let message = err.map_or_default(|e| e.to_string());
        assert!(
            message.contains("only ever certifies with the dev root"),
            "{message}"
        );
        // nothing was written
        assert!(!dir.0.join("dev_pack.seed").exists());
        assert!(!dir.0.join("dev_pack.cert").exists());
    }

    #[test]
    fn accepts_the_dev_root_given_as_a_file() {
        let dir = TempDir::new("keygen_dev_root");
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.join("dev_root.seed");
        std::fs::write(&root, DEV_ROOT_SEED).unwrap();
        assert!(run(&args(&dir.0, PurposeArg::Pack, Some(root))).is_ok());
    }

    #[test]
    fn never_overwrites_a_key() {
        let dir = TempDir::new("keygen_exists");
        let first = run(&args(&dir.0, PurposeArg::Pack, None)).unwrap();
        let before = std::fs::read(&first.seed).unwrap();
        let err = run(&args(&dir.0, PurposeArg::Pack, None)).err();
        assert!(matches!(err, Some(KeygenError::Exists { .. })), "{err:?}");
        assert_eq!(std::fs::read(&first.seed).unwrap(), before);
    }

    #[test]
    fn refuses_a_name_with_a_path() {
        let dir = TempDir::new("keygen_name");
        for name in ["../escape", "a/b", ""] {
            let mut a = args(&dir.0, PurposeArg::Pack, None);
            a.name = Some(name.into());
            assert!(
                matches!(run(&a), Err(KeygenError::BadName { .. })),
                "{name}"
            );
        }
    }
}
