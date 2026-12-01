//! `cargo xtask root`: the offline root key tasks. run these only on a machine
//! that never touches a network (docs/formats/common/INTEGRITY.md#keys):
//!
//! - `root new` makes a root key: a raw 32 byte seed, owner only on unix
//! - `root pubkey` logs a root key's public half as a `ROOT_PUBLIC_KEYS` entry
//! - `root certify` certifies a signing key's public half (a `.pub` file from
//!   `keygen --uncertified`) and writes its certificate
//!
//! only public halves and certificates leave the offline machine. seeds are
//! never printed or logged, and the dev root is refused: use `keygen` for it

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use runtime_assets::pack::insecure_dev_root::DEV_ROOT_PUBLIC_KEY;
use runtime_assets::pack::writers::{KeyFileError, certify, encode_certificate, read_signing_key};
use runtime_assets::pack::{Purpose, cert_digest, key_id};
use runtime_consts::integrity::ROOT_PUBLIC_KEYS;
use snafu::{ResultExt, Snafu, ensure};
use tracing::{info, warn};

use crate::keygen::{PurposeArg, hex, write_new};

#[derive(Debug, Subcommand)]
pub enum RootCommand {
    /// Make a new root key. Offline machines only
    New(NewArgs),

    /// Log a root key's public half as a `ROOT_PUBLIC_KEYS` entry
    Pubkey(PubkeyArgs),

    /// Certify a signing key's public half with a root key. Offline machines
    /// only
    Certify(CertifyArgs),
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// File the root seed is written to. Must not exist
    #[arg(long)]
    pub out: PathBuf,
}

#[derive(Debug, Args)]
pub struct PubkeyArgs {
    /// Root seed file
    #[arg(long)]
    pub root: PathBuf,
}

#[derive(Debug, Args)]
pub struct CertifyArgs {
    /// Root seed file to certify with
    #[arg(long)]
    pub root: PathBuf,

    /// The signing key's `.pub` file: 64 hex characters
    #[arg(long)]
    pub public_key: PathBuf,

    /// What the signing key may sign. Must match how it will be used
    #[arg(long, value_enum)]
    pub purpose: PurposeArg,

    /// File the certificate is written to. Must not exist
    #[arg(long)]
    pub out: PathBuf,
}

#[derive(Debug, Snafu)]
pub enum RootError {
    /// failed to read root key `path`
    #[snafu(display("failed to read root key `{}`", path.display()))]
    ReadRoot {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: KeyFileError,
    },

    /// `path` is the insecure dev root. it's never a real root: use `cargo x
    /// keygen` for dev keys
    #[snafu(display(
        "`{}` is the insecure dev root. it's never a real root: use `cargo x keygen` for dev keys",
        path.display()
    ))]
    DevRoot {
        /// the path involved
        path: PathBuf,
    },

    /// failed to generate a random seed
    #[snafu(display("failed to generate a random seed"))]
    Random {
        /// the error underneath
        source: getrandom::Error,
    },

    /// failed to write `path`
    #[snafu(display("failed to write `{}`", path.display()))]
    Write {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: Box<crate::keygen::KeygenError>,
    },

    /// failed to read public key file `path`
    #[snafu(display("failed to read public key file `{}`", path.display()))]
    ReadPublic {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `path` isn't a public key file: it must be 64 hex characters (a `.pub`
    /// from `keygen --uncertified`)
    #[snafu(display(
        "`{}` isn't a public key file: it must be 64 hex characters (a `.pub` from `keygen --uncertified`)",
        path.display()
    ))]
    PublicFormat {
        /// the path involved
        path: PathBuf,
    },

    /// `path` isn't a usable ed25519 public key (not a valid point, or a weak
    /// one)
    #[snafu(display(
        "`{}` isn't a usable ed25519 public key (not a valid point, or a weak one)",
        path.display()
    ))]
    PublicInvalid {
        /// the path involved
        path: PathBuf,
    },

    /// `path` is the root key's own public half. a root never certifies itself
    #[snafu(display(
        "`{}` is the root key's own public half. a root never certifies itself",
        path.display()
    ))]
    PublicIsRoot {
        /// the path involved
        path: PathBuf,
    },

    /// failed to encode the certificate
    #[snafu(display("failed to encode the certificate"))]
    Encode {
        /// the error underneath
        source: KeyFileError,
    },

    /// the certificate didn't verify against the root after signing
    #[snafu(display("the certificate didn't verify against the root after signing"))]
    SelfCheck,
}

pub fn run(command: &RootCommand) -> Result<(), RootError> {
    match command {
        RootCommand::New(args) => new(args).map(drop),
        RootCommand::Pubkey(args) => pubkey(args).map(drop),
        RootCommand::Certify(args) => run_certify(args).map(drop),
    }
}

/// makes a root key at `args.out` and returns its public half
#[tracing::instrument(skip_all, fields(out = %args.out.display()))]
pub fn new(args: &NewArgs) -> Result<[u8; 32], RootError> {
    warn!("Making a ROOT key. Only do this on a machine that never touches a network");
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).context(RandomSnafu)?;
    let key = SigningKey::from_bytes(&seed);
    seed.fill(0);
    write_new(&args.out, &key.to_bytes()).map_err(|source| RootError::Write {
        path: args.out.clone(),
        source: Box::new(source),
    })?;
    let public = key.verifying_key().to_bytes();
    info!(
        "Wrote a root key to `{}` (keep it offline and back it up). Run `root pubkey` for its ROOT_PUBLIC_KEYS entry",
        args.out.display()
    );
    log_public(&public);
    Ok(public)
}

/// logs the root key's public half and returns it
pub fn pubkey(args: &PubkeyArgs) -> Result<[u8; 32], RootError> {
    let root = read_root(&args.root)?;
    let public = root.verifying_key().to_bytes();
    log_public(&public);
    Ok(public)
}

/// certifies the public key in `args.public_key` and writes the certificate
#[tracing::instrument(skip_all, fields(purpose = ?args.purpose, out = %args.out.display()))]
pub fn run_certify(args: &CertifyArgs) -> Result<(), RootError> {
    let root = read_root(&args.root)?;
    let root_public = root.verifying_key().to_bytes();
    let public = read_public(&args.public_key)?;
    ensure!(
        public != root_public,
        PublicIsRootSnafu {
            path: &args.public_key
        }
    );

    let purpose = Purpose::from(args.purpose);
    let cert = certify(&root, purpose, public);
    // check what was signed before it leaves this machine
    let signature = Signature::from_bytes(cert.root_signature());
    root.verifying_key()
        .verify_strict(&cert_digest(purpose, &public), &signature)
        .ok()
        .ok_or(RootError::SelfCheck)?;
    let bytes = encode_certificate(&cert).context(EncodeSnafu)?;
    write_new(&args.out, &bytes).map_err(|source| RootError::Write {
        path: args.out.clone(),
        source: Box::new(source),
    })?;

    if !ROOT_PUBLIC_KEYS.contains(&root_public) {
        warn!(
            "This root (key id {}) isn't in ROOT_PUBLIC_KEYS yet, so no build trusts this certificate until it's added",
            hex(&key_id(&root_public))
        );
    }
    info!(
        "Certified {purpose:?} key {} with root {}: wrote `{}`",
        hex(&key_id(&public)),
        hex(&key_id(&root_public)),
        args.out.display()
    );
    Ok(())
}

/// reads a root seed file, refusing the dev root
fn read_root(path: &Path) -> Result<SigningKey, RootError> {
    let root = read_signing_key(path).context(ReadRootSnafu { path })?;
    ensure!(
        root.verifying_key().to_bytes() != DEV_ROOT_PUBLIC_KEY,
        DevRootSnafu { path }
    );
    Ok(root)
}

/// reads a `.pub` file: 64 hex characters, surrounding whitespace allowed
fn read_public(path: &Path) -> Result<[u8; 32], RootError> {
    let text = std::fs::read_to_string(path).context(ReadPublicSnafu { path })?;
    let public = parse_hex32(text.trim()).ok_or_else(|| PublicFormatSnafu { path }.build())?;
    let usable = VerifyingKey::from_bytes(&public).is_ok_and(|key| !key.is_weak());
    ensure!(usable, PublicInvalidSnafu { path });
    Ok(public)
}

fn parse_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// the public half as a line to paste into `ROOT_PUBLIC_KEYS`
fn rust_entry(public: &[u8; 32]) -> String {
    let bytes: Vec<String> = public.iter().map(|b| format!("0x{b:02x}")).collect();
    format!("[{}],", bytes.join(", "))
}

fn log_public(public: &[u8; 32]) {
    info!(
        "Root public key, key id {}. ROOT_PUBLIC_KEYS entry:\n    {}",
        hex(&key_id(public)),
        rust_entry(public)
    );
}

#[cfg(test)]
mod tests {
    use runtime_assets::pack::insecure_dev_root::DEV_ROOT_SEED;
    use runtime_assets::pack::writers::read_certificate;

    use super::*;

    /// a fresh folder in the temp dir, removed when dropped
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("terobit_xtask_root_{}_{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn certify_args(
        dir: &Path,
        root: PathBuf,
        public: PathBuf,
        purpose: PurposeArg,
    ) -> CertifyArgs {
        CertifyArgs {
            root,
            public_key: public,
            purpose,
            out: dir.join("signing.cert"),
        }
    }

    fn write_pub(dir: &Path, public: &[u8; 32]) -> PathBuf {
        let path = dir.join("signing.pub");
        std::fs::write(&path, format!("{}\n", hex(public))).unwrap();
        path
    }

    #[test]
    fn new_then_certify_makes_a_certificate_the_root_signed() {
        let dir = TempDir::new("flow");
        let root_path = dir.0.join("root.seed");
        let root_public = new(&NewArgs {
            out: root_path.clone(),
        })
        .unwrap();
        assert_eq!(std::fs::metadata(&root_path).unwrap().len(), 32);
        assert_eq!(
            pubkey(&PubkeyArgs {
                root: root_path.clone()
            })
            .unwrap(),
            root_public
        );

        let signing = SigningKey::from_bytes(&[7; 32]);
        let public = signing.verifying_key().to_bytes();
        let pub_path = write_pub(&dir.0, &public);
        let args = certify_args(&dir.0, root_path, pub_path, PurposeArg::Pack);
        run_certify(&args).unwrap();

        let cert = read_certificate(&args.out).unwrap();
        assert_eq!(cert.purpose(), Purpose::Pack);
        assert_eq!(cert.public_key(), &public);
        assert_eq!(cert.root_key_id(), &key_id(&root_public));
        let root = VerifyingKey::from_bytes(&root_public).unwrap();
        assert!(
            root.verify_strict(
                &cert_digest(Purpose::Pack, &public),
                &Signature::from_bytes(cert.root_signature())
            )
            .is_ok()
        );
        // and the signing key can sign packs with it
        let key_path = dir.0.join("signing.seed");
        std::fs::write(&key_path, signing.to_bytes()).unwrap();
        assert!(runtime_assets::pack::writers::load_pack_signer(&key_path, &args.out).is_ok());
    }

    #[test]
    fn new_never_overwrites() {
        let dir = TempDir::new("exists");
        let out = dir.0.join("root.seed");
        std::fs::write(&out, [1u8; 32]).unwrap();
        assert!(new(&NewArgs { out: out.clone() }).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), vec![1u8; 32]);
    }

    #[cfg(unix)]
    #[test]
    fn root_seed_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("mode");
        let out = dir.0.join("root.seed");
        new(&NewArgs { out: out.clone() }).unwrap();
        let mode = std::fs::metadata(&out).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn refuses_the_dev_root() {
        let dir = TempDir::new("dev");
        let root = dir.0.join("dev_root.seed");
        std::fs::write(&root, DEV_ROOT_SEED).unwrap();
        assert!(matches!(
            pubkey(&PubkeyArgs { root: root.clone() }),
            Err(RootError::DevRoot { .. })
        ));
        let pub_path = write_pub(&dir.0, &[9; 32]);
        let args = certify_args(&dir.0, root, pub_path, PurposeArg::Pack);
        assert!(matches!(run_certify(&args), Err(RootError::DevRoot { .. })));
        assert!(!args.out.exists());
    }

    #[test]
    fn refuses_bad_public_key_files() {
        let dir = TempDir::new("bad_pub");
        let root = dir.0.join("root.seed");
        std::fs::write(&root, [3u8; 32]).unwrap();
        let root_public = SigningKey::from_bytes(&[3; 32]).verifying_key().to_bytes();
        // the identity point is weak
        let mut weak = [0u8; 32];
        weak[0] = 1;
        let cases: Vec<(&str, String)> = vec![
            ("short", "ab".repeat(31)),
            ("long", "ab".repeat(33)),
            ("not_hex", "zz".repeat(32)),
            (
                "raw_bytes",
                String::from_utf8_lossy(&[0x41; 32]).into_owned(),
            ),
            ("weak", hex(&weak)),
            ("root_itself", hex(&root_public)),
        ];
        for (name, text) in cases {
            let pub_path = dir.0.join(format!("{name}.pub"));
            std::fs::write(&pub_path, text).unwrap();
            let mut args = certify_args(&dir.0, root.clone(), pub_path, PurposeArg::License);
            args.out = dir.0.join(format!("{name}.cert"));
            assert!(run_certify(&args).is_err(), "{name}");
            assert!(!args.out.exists(), "{name}");
        }
    }

    #[test]
    fn errors_never_contain_the_root_seed() {
        let dir = TempDir::new("secret");
        let root = dir.0.join("root.seed");
        std::fs::write(&root, [0xcd; 32]).unwrap();
        let pub_path = dir.0.join("bad.pub");
        std::fs::write(&pub_path, "nope").unwrap();
        let args = certify_args(&dir.0, root, pub_path, PurposeArg::Pack);
        let err = run_certify(&args).err().unwrap();
        let report = snafu::Report::from_error(&err).to_string();
        assert!(!report.contains(&"cd".repeat(32)), "{report}");
    }

    #[test]
    fn rust_entry_is_32_hex_bytes() {
        let entry = rust_entry(&[0xab; 32]);
        assert!(entry.starts_with("[0xab, ") && entry.ends_with("],"));
        assert_eq!(entry.matches("0xab").count(), 32);
    }
}
