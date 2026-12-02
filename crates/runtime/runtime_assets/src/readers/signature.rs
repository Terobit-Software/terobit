//! checks a pack's signature section: the certificate against the trusted
//! roots, then the signature over the manifest bytes exactly as stored. see
//! "verifying" in docs/formats/tbsig/v1.md and "certificates" in
//! docs/formats/common/INTEGRITY.md
//!
//! errors name what failed and the key id (a hash prefix, not key material),
//! never a key itself

use std::{collections::HashSet, ops::RangeInclusive};

use ed25519_dalek::{Signature, VerifyingKey};
use runtime_consts::pack::TBSIG_CURRENT_VERSION;
use snafu::{ensure, OptionExt, ResultExt};
use tracing::debug;

use super::archive::{decode_exact, hex, section_header};
use crate::{
    pack::{cert_digest, key_id, pack_digest, Certificate, MagicValue, Purpose, SignatureV1},
    readers::tbpk::{
        CertificateSignatureInvalidSnafu, InvalidRootKeySnafu, InvalidSigningKeySnafu,
        NoTrustedRootsSnafu, PackReadError, PackSignatureInvalidSnafu, RevokedRootSnafu,
        RevokedSigningKeySnafu, SectionHeaderSnafu, UnknownRootSnafu, WeakSigningKeySnafu,
        WrongCertificatePurposeSnafu,
    },
    RuntimePackConfig,
};

/// `.tbsig` versions this build reads
const TBSIG_VERSIONS: RangeInclusive<u16> = 1..=TBSIG_CURRENT_VERSION;

/// public keys that are no longer trusted, root or signing, as full 32 byte
/// ed25519 keys. a certificate signed by a revoked root, or for a revoked
/// signing key, is refused
///
/// TODO(TODO.md F2): load this from the cached, root signed revocation list
/// once that has a format (docs/formats/common/INTEGRITY.md#revocation).
/// until then it's empty unless something sets it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RevokedKeys(HashSet<[u8; 32]>);

impl RevokedKeys {
    /// no keys revoked
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// revokes `public_key`. returns whether it wasn't revoked already
    pub fn insert(&mut self, public_key: [u8; 32]) -> bool {
        self.0.insert(public_key)
    }

    /// whether `public_key` is revoked
    #[must_use]
    pub fn contains(&self, public_key: &[u8; 32]) -> bool {
        self.0.contains(public_key)
    }

    /// how many keys are revoked
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// whether no keys are revoked
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<[u8; 32]> for RevokedKeys {
    fn from_iter<I: IntoIterator<Item = [u8; 32]>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// decodes the signature section and verifies it over `manifest_raw`, the
/// whole manifest section exactly as read, header included. the manifest
/// must not be decoded before this passes
pub fn verify_pack_signature(
    signature_raw: &[u8],
    manifest_raw: &[u8],
    config: &RuntimePackConfig,
) -> Result<SignatureV1, PackReadError> {
    let header = section_header(signature_raw, MagicValue::TBSG, TBSIG_VERSIONS).context(
        SectionHeaderSnafu {
            section: "signature",
        },
    )?;
    let body = signature_raw
        .get(header.header_length as usize..)
        .unwrap_or_default();
    let signature: SignatureV1 = decode_exact("signature", body)?;

    let cert = signature.cert();
    let key = check_certificate(
        cert,
        Purpose::Pack,
        &config.trusted_roots(),
        config.get_revoked_keys(),
    )?;

    let digest = pack_digest(manifest_raw);
    let key_id = hex(&key_id(cert.public_key()));
    key.verify_strict(&digest, &Signature::from_bytes(signature.signature()))
        .ok()
        .context(PackSignatureInvalidSnafu {
            key_id: key_id.as_str(),
        })?;
    debug!(
        "Pack signature verified: {} manifest bytes signed by pack key {key_id}, certified by root {}",
        manifest_raw.len(),
        hex(cert.root_key_id())
    );
    Ok(signature)
}

/// checks `cert` as INTEGRITY.md says: its root is one of `roots` and isn't
/// revoked, the root signed it, it's for `expected`, and its key isn't
/// revoked or weak. returns the certified key
pub fn check_certificate(
    cert: &Certificate,
    expected: Purpose,
    roots: &[[u8; 32]],
    revoked: &RevokedKeys,
) -> Result<VerifyingKey, PackReadError> {
    let root_key_id = hex(cert.root_key_id());
    ensure!(
        !roots.is_empty(),
        NoTrustedRootsSnafu {
            root_key_id: root_key_id.as_str()
        }
    );
    // 8 bytes can collide, so every root with this id is tried. a collision
    // among a handful of built in roots is astronomically unlikely anyway
    let mut matching = roots
        .iter()
        .filter(|root| key_id(root) == *cert.root_key_id())
        .peekable();
    ensure!(
        matching.peek().is_some(),
        UnknownRootSnafu {
            root_key_id: root_key_id.as_str(),
            trusted: roots.len()
        }
    );

    let digest = cert_digest(cert.purpose(), cert.public_key());
    let root_signature = Signature::from_bytes(cert.root_signature());
    let mut certified = false;
    for root in matching {
        // a revoked root is refused even though it's built in: revoking it
        // shouldn't have to wait for a client update
        ensure!(
            !revoked.contains(root),
            RevokedRootSnafu {
                root_key_id: root_key_id.as_str()
            }
        );
        let root_key = VerifyingKey::from_bytes(root)
            .ok()
            .filter(|key| !key.is_weak())
            .context(InvalidRootKeySnafu {
                root_key_id: root_key_id.as_str(),
            })?;
        if root_key.verify_strict(&digest, &root_signature).is_ok() {
            certified = true;
            break;
        }
    }
    ensure!(
        certified,
        CertificateSignatureInvalidSnafu {
            root_key_id: root_key_id.as_str()
        }
    );

    ensure!(
        cert.purpose() == expected,
        WrongCertificatePurposeSnafu {
            expected,
            found: cert.purpose()
        }
    );

    let key_id = hex(&key_id(cert.public_key()));
    ensure!(
        !revoked.contains(cert.public_key()),
        RevokedSigningKeySnafu {
            key_id: key_id.as_str()
        }
    );
    let key = VerifyingKey::from_bytes(cert.public_key())
        .ok()
        .context(InvalidSigningKeySnafu {
            key_id: key_id.as_str(),
        })?;
    ensure!(
        !key.is_weak(),
        WeakSigningKeySnafu {
            key_id: key_id.as_str()
        }
    );
    Ok(key)
}
