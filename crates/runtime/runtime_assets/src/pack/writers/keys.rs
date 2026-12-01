//! signing key files, for tools that sign packs. a signing key is stored as
//! its raw 32 byte ed25519 seed, and its certificate as the postcard encoded
//! `Certificate`, with no header. neither is ever logged

use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer, SigningKey};
use snafu::{ResultExt, Snafu, ensure};

use crate::pack::writers::{PackSigner, PackSignerError};
use crate::pack::{Certificate, Purpose, cert_digest, key_id};

/// a signing key or certificate file that couldn't be read or used
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum KeyFileError {
    #[snafu(display("failed to read key file `{}`", path.display()))]
    ReadKey {
        path: PathBuf,
        source: std::io::Error,
    },

    #[snafu(display(
        "key file `{}` is {len} bytes, a signing key file is exactly 32 (a raw ed25519 seed)",
        path.display()
    ))]
    KeyLen { path: PathBuf, len: u64 },

    #[snafu(display("failed to read certificate file `{}`", path.display()))]
    ReadCertificate {
        path: PathBuf,
        source: std::io::Error,
    },

    #[snafu(display(
        "certificate file `{}` is {len} bytes, more than a certificate can be",
        path.display()
    ))]
    CertificateTooLarge { path: PathBuf, len: u64 },

    #[snafu(display("certificate file `{}` isn't a postcard encoded certificate", path.display()))]
    DecodeCertificate {
        path: PathBuf,
        source: postcard::Error,
    },

    #[snafu(display(
        "certificate file `{}` has {len} bytes after the certificate",
        path.display()
    ))]
    CertificateTrailingBytes { path: PathBuf, len: usize },

    #[snafu(display(
        "key `{}` and certificate `{}` can't sign packs together",
        key.display(),
        cert.display()
    ))]
    Signer {
        key: PathBuf,
        cert: PathBuf,
        source: PackSignerError,
    },

    #[snafu(display("failed to encode the certificate"))]
    EncodeCertificate { source: postcard::Error },
}

/// the bytes a postcard certificate takes: a 1 byte purpose, then the 32, 8
/// and 64 byte arrays, each after its 1 byte length
const MAX_CERTIFICATE_LEN: u64 = 1 + (1 + 32) + (1 + 8) + (1 + 64);

/// `root` certifies `public_key` for `purpose`
pub fn certify(root: &SigningKey, purpose: Purpose, public_key: [u8; 32]) -> Certificate {
    let root_public = root.verifying_key().to_bytes();
    let signature = root.sign(&cert_digest(purpose, &public_key)).to_bytes();
    Certificate::new(purpose, public_key, key_id(&root_public), signature)
}

/// the certificate as stored in a certificate file
pub fn encode_certificate(cert: &Certificate) -> Result<Vec<u8>, KeyFileError> {
    postcard::to_allocvec(cert).context(EncodeCertificateSnafu)
}

/// reads a signing key file: exactly 32 bytes, the ed25519 seed
pub fn read_signing_key(path: &Path) -> Result<SigningKey, KeyFileError> {
    let len = std::fs::metadata(path)
        .context(ReadKeySnafu { path })?
        .len();
    ensure!(len == 32, KeyLenSnafu { path, len });
    let bytes = std::fs::read(path).context(ReadKeySnafu { path })?;
    let len = bytes.len() as u64;
    let seed: [u8; 32] = bytes
        .try_into()
        .ok()
        .ok_or_else(|| KeyLenSnafu { path, len }.build())?;
    Ok(SigningKey::from_bytes(&seed))
}

/// reads a certificate file. only decodes it, the root signature is checked
/// by whoever reads what it signs
pub fn read_certificate(path: &Path) -> Result<Certificate, KeyFileError> {
    let len = std::fs::metadata(path)
        .context(ReadCertificateSnafu { path })?
        .len();
    ensure!(
        len <= MAX_CERTIFICATE_LEN,
        CertificateTooLargeSnafu { path, len }
    );
    let bytes = std::fs::read(path).context(ReadCertificateSnafu { path })?;
    let (cert, rest) = postcard::take_from_bytes::<Certificate>(&bytes)
        .context(DecodeCertificateSnafu { path })?;
    ensure!(
        rest.is_empty(),
        CertificateTrailingBytesSnafu {
            path,
            len: rest.len()
        }
    );
    Ok(cert)
}

/// a `PackSigner` from a signing key file and its certificate file
pub fn load_pack_signer(key: &Path, cert: &Path) -> Result<PackSigner, KeyFileError> {
    let signing_key = read_signing_key(key)?;
    let certificate = read_certificate(cert)?;
    PackSigner::new(signing_key, certificate).context(SignerSnafu { key, cert })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::insecure_dev_root::DEV_ROOT_SEED;

    fn temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("terobit_keys_{}_{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn certificate_file_round_trips() {
        let root = SigningKey::from_bytes(&DEV_ROOT_SEED);
        let key = SigningKey::from_bytes(&[3; 32]);
        let cert = certify(&root, Purpose::Pack, key.verifying_key().to_bytes());
        let bytes = encode_certificate(&cert).unwrap();
        assert!(bytes.len() as u64 <= MAX_CERTIFICATE_LEN);
        let path = temp("cert", &bytes);
        assert_eq!(read_certificate(&path).unwrap(), cert);

        let mut longer = bytes.clone();
        longer.push(0);
        let long = temp("cert_long", &longer);
        // every certificate encodes to the same length, which is the most
        // allowed, so a longer file is refused before it's read
        assert_eq!(bytes.len() as u64, MAX_CERTIFICATE_LEN);
        assert!(matches!(
            read_certificate(&long),
            Err(KeyFileError::CertificateTooLarge { len: 109, .. })
        ));
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(long);
    }

    #[test]
    fn key_file_must_be_32_bytes() {
        for len in [0, 31, 33, 64] {
            let path = temp(&format!("key_{len}"), &vec![1; len]);
            assert!(matches!(
                read_signing_key(&path),
                Err(KeyFileError::KeyLen { .. })
            ));
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn signer_needs_a_matching_pack_certificate() {
        let root = SigningKey::from_bytes(&DEV_ROOT_SEED);
        let key = SigningKey::from_bytes(&[4; 32]);
        let key_path = temp("signer_key", &key.to_bytes());

        let other = certify(&root, Purpose::Pack, [9; 32]);
        let other_path = temp("signer_other", &encode_certificate(&other).unwrap());
        assert!(matches!(
            load_pack_signer(&key_path, &other_path),
            Err(KeyFileError::Signer {
                source: PackSignerError::KeyMismatch { .. },
                ..
            })
        ));

        let license = certify(&root, Purpose::License, key.verifying_key().to_bytes());
        let license_path = temp("signer_license", &encode_certificate(&license).unwrap());
        assert!(matches!(
            load_pack_signer(&key_path, &license_path),
            Err(KeyFileError::Signer {
                source: PackSignerError::WrongPurpose { .. },
                ..
            })
        ));

        let good = certify(&root, Purpose::Pack, key.verifying_key().to_bytes());
        let good_path = temp("signer_good", &encode_certificate(&good).unwrap());
        assert!(load_pack_signer(&key_path, &good_path).is_ok());

        for path in [key_path, other_path, license_path, good_path] {
            let _ = std::fs::remove_file(path);
        }
    }
}
