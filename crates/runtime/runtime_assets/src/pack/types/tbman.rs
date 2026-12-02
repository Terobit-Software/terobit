use runtime_consts::pack::TBMAN_CURRENT_VERSION;

use crate::pack::{encode_file, CommonHeader, EncodeError, MagicValue, PhysicsV1, Signed};

/// a `.tbman` file. not serde, encode with `TbManifest::encode`
pub struct TbManifest {
    /// the common header, magic `TBMN`
    pub header: CommonHeader,
    /// the body, postcard encoded
    pub body: ManifestV1,
}

impl TbManifest {
    /// encodes the whole file once, so the bytes that get signed are the bytes
    /// that get written
    ///
    /// # Errors
    ///
    /// Returns a [`EncodeError`] saying what failed.
    pub fn encode(body: ManifestV1) -> Result<Signed<Self>, EncodeError> {
        let (header, raw) = encode_file(MagicValue::TBMN, TBMAN_CURRENT_VERSION, &body)?;
        Ok(Signed {
            raw,
            parsed: Self { header, body },
        })
    }
}

/// not `Eq`: `physics` holds floats
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct ManifestV1 {
    /// which side this pack is for. covered by the signature, so it can't be
    /// swapped
    pub target: Target,
    /// the realm (game) this pack belongs to
    pub realm_id: u64,
    /// the developer who owns the realm
    pub owner_id: u64,
    /// whether playing needs a license. see tblic
    pub access: Access,
    /// version of this pack's content, bumped on every publish. the client and
    /// server pack from one publish share the same value, and online play
    /// rejects a client whose `pack_version` doesn't match the server's.
    /// not related to the format version in the header.
    pub pack_version: u32,
    /// the realm's physics settings, the same in both packs
    pub physics: PhysicsV1,
    /// sorted by path, byte order
    pub files: Vec<FileEntry>,
    /// every asset, by id
    pub assets: Vec<AssetEntry>,
    /// every wasm module, by id
    pub modules: Vec<ModuleEntry>,
    /// the pack index, which says where every file's bytes are and holds every
    /// chunk's hash
    pub index: IndexRef,
}

/// postcard encodes the variant index, so the declaration order is the wire
/// format: `Client` = 0, `Server` = 1
#[derive(serde::Serialize, serde::Deserialize, Copy, Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// the pack the client loads
    Client = 0,
    /// the pack the server loads
    Server = 1,
}

/// postcard encodes the variant index, so the declaration order is the wire
/// format: `Free` = 0, `Licensed` = 1. the lowercase rename only affects the
/// toml source manifest
#[derive(serde::Serialize, serde::Deserialize, Copy, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// anyone can play
    Free = 0,
    /// the client needs a valid license for this realm and the last logged in
    /// user
    Licensed = 1,
}

/// one file in the pack
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// see path rules in conventions
    pub path: String,
    /// uncompressed size in bytes
    pub size: u64,
}

/// an asset id and the file it names
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    /// `namespace:name`, see conventions
    pub id: String,
    /// index into `files`
    pub file: u32,
}

/// a module id and the wasm file it names
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ModuleEntry {
    /// `namespace:name`, see conventions
    pub id: String,
    /// index into `files`, must be a `.wasm` file
    pub file: u32,
}

/// where the manifest says the index is, so a signed manifest vouches for it
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct IndexRef {
    /// exact length of the index in bytes
    pub len: u64,
    /// hash(INDEX, index bytes), see integrity
    pub hash: [u8; 32],
}
