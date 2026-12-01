use runtime_consts::integrity::{CERT, KEY_ID, PACK};
use serde_with::{Bytes, serde_as};

#[serde_as]
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    /// what this key may sign
    purpose: Purpose,
    /// the signing key's ed25519 public key
    #[serde_as(as = "Bytes")]
    public_key: [u8; 32],
    /// first 8 bytes of hash(KEY_ID, root public key). picks the root key, not
    /// a security check
    #[serde_as(as = "Bytes")]
    root_key_id: [u8; 8],
    /// root key's ed25519 signature over hash(CERT, [purpose as u8] ++
    /// public_key)
    #[serde_as(as = "Bytes")]
    root_signature: [u8; 64],
}

impl Certificate {
    pub fn new(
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

    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    pub fn public_key(&self) -> &[u8; 32] {
        &self.public_key
    }

    pub fn root_key_id(&self) -> &[u8; 8] {
        &self.root_key_id
    }

    pub fn root_signature(&self) -> &[u8; 64] {
        &self.root_signature
    }
}

/// a public key's id: the first 8 bytes of hash(KEY_ID, public key). picks a
/// key out of a list, it isn't a security check
pub fn key_id(public_key: &[u8; 32]) -> [u8; 8] {
    let [a, b, c, d, e, f, g, h, ..] = blake3::derive_key(KEY_ID, public_key);
    [a, b, c, d, e, f, g, h]
}

/// what a root key signs to certify a key, hash(CERT, [purpose as u8] ++
/// public_key)
pub fn cert_digest(purpose: Purpose, public_key: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(CERT);
    hasher.update(&[purpose as u8]);
    hasher.update(public_key);
    *hasher.finalize().as_bytes()
}

/// what a pack signing key signs, hash(PACK, manifest bytes)
pub fn pack_digest(manifest_raw: &[u8]) -> [u8; 32] {
    blake3::derive_key(PACK, manifest_raw)
}

/// postcard encodes the variant index, so the declaration order is the wire
/// format: `Pack` = 0, `License` = 1
#[derive(serde::Serialize, serde::Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum Purpose {
    Pack = 0,
    License = 1,
}
