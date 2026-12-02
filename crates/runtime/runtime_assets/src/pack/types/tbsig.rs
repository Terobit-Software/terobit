use runtime_consts::pack::TBSIG_CURRENT_VERSION;
use serde_with::{serde_as, Bytes};

use crate::pack::{encode_file, Certificate, CommonHeader, EncodeError, MagicValue};

/// a `.tbsig` file
pub struct TbSignature {
    /// the common header, magic `TBSG`
    header: CommonHeader,
    /// the body, postcard encoded
    body: SignatureV1,
}

impl TbSignature {
    /// a `.tbsig` file around `body`
    ///
    /// # Errors
    ///
    /// Returns an [`EncodeError`] if `body` can't be encoded.
    pub fn new(body: SignatureV1) -> Result<Self, EncodeError> {
        let (header, _) = encode_file(MagicValue::TBSG, TBSIG_CURRENT_VERSION, &body)?;
        Ok(Self { header, body })
    }

    /// the whole `.tbsig` file, header then body
    ///
    /// # Errors
    ///
    /// Returns a [`EncodeError`] saying what failed.
    pub fn to_bytes(&self) -> Result<Vec<u8>, EncodeError> {
        encode_file(MagicValue::TBSG, TBSIG_CURRENT_VERSION, &self.body).map(|(_, raw)| raw)
    }

    /// the file's common header
    #[must_use]
    pub const fn header(&self) -> &CommonHeader {
        &self.header
    }

    /// the signature itself
    #[must_use]
    pub const fn body(&self) -> &SignatureV1 {
        &self.body
    }
}

/// a pack's signature and the certificate of the key that made it
#[serde_as]
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SignatureV1 {
    /// the key that made `signature`. purpose must be Pack
    cert: Certificate,
    /// ed25519 by `cert.public_key` over hash(PACK, manifest bytes)
    #[serde_as(as = "Bytes")]
    signature: [u8; 64],
}

impl SignatureV1 {
    /// a signature made by `cert`'s key
    #[must_use]
    pub const fn new(cert: Certificate, signature: [u8; 64]) -> Self {
        Self { cert, signature }
    }

    /// the certificate of the key that signed
    #[must_use]
    pub const fn cert(&self) -> &Certificate {
        &self.cert
    }

    /// the ed25519 signature
    #[must_use]
    pub const fn signature(&self) -> &[u8; 64] {
        &self.signature
    }
}
