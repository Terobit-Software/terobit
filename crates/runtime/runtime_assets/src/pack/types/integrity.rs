use runtime_consts::integrity::{CERT, KEY_ID, PACK};
use serde_with::{serde_as, Bytes};

/// a root key's statement that a signing key may sign one kind of file
#[serde_as]
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    /// what this key may sign
    purpose: Purpose,
    /// the signing key's ed25519 public key
    #[serde_as(as = "Bytes")]
    public_key: [u8; 32],
    /// first 8 bytes of `hash(KEY_ID`, root public key). picks the root key,
    /// not a security check
    #[serde_as(as = "Bytes")]
    root_key_id: [u8; 8],
    /// root key's ed25519 signature over hash(CERT, [purpose as u8] ++
    /// `public_key`)
    #[serde_as(as = "Bytes")]
    root_signature: [u8; 64],
}

impl Certificate {
    /// a certificate from its parts; [`certify`](crate::pack::writers::certify)
    /// makes a signed one
    #[must_use]
    pub const fn new(
        purpose: Purpose,
        public_key: [u8; 32],
        root_key_id: [u8; 8],
        root_signature: [u8; 64],
    ) -> Self {
        Self {
            purpose,
            public_key,
            root_key_id,
            root_signature,
        }
    }

    /// what the certified key may sign
    #[must_use]
    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// the certified key's ed25519 public key
    #[must_use]
    pub const fn public_key(&self) -> &[u8; 32] {
        &self.public_key
    }

    /// the id of the root key that signed it
    #[must_use]
    pub const fn root_key_id(&self) -> &[u8; 8] {
        &self.root_key_id
    }

    /// the root key's signature over the certificate
    #[must_use]
    pub const fn root_signature(&self) -> &[u8; 64] {
        &self.root_signature
    }
}

/// a public key's id: the first 8 bytes of `hash(KEY_ID`, public key). picks a
/// key out of a list, it isn't a security check
#[must_use]
pub fn key_id(public_key: &[u8; 32]) -> [u8; 8] {
    let hash = blake3::derive_key(KEY_ID, public_key);
    // a 32 byte hash always has a first 8 byte chunk
    hash.first_chunk::<8>().copied().unwrap_or_default()
}

/// what a root key signs to certify a key, hash(CERT, [purpose as u8] ++
/// `public_key`)
#[must_use]
pub fn cert_digest(purpose: Purpose, public_key: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(CERT);
    hasher.update(&[purpose as u8]);
    hasher.update(public_key);
    *hasher.finalize().as_bytes()
}

/// what a pack signing key signs, hash(PACK, manifest bytes)
#[must_use]
pub fn pack_digest(manifest_raw: &[u8]) -> [u8; 32] {
    blake3::derive_key(PACK, manifest_raw)
}

/// postcard encodes the variant index, so the declaration order is the wire
/// format: `Pack` = 0, `License` = 1
#[derive(serde::Serialize, serde::Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum Purpose {
    /// signs packs
    Pack = 0,
    /// signs licenses
    License = 1,
}
