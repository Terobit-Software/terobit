use runtime_consts::pack::HEADER_LEN;
use snafu::{ResultExt, Snafu};

/// a file's magic value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MagicValue {
    /// pack file - the below files in one (tbmn, tbsg, ...)
    TBPK,
    /// manifest file - gives details about the file
    TBMN,
    /// signature file - signs the file to prevent tampering
    TBSG,
    /// license file - a license
    /// TODO: discern the difference between a signature and a license
    TBLC,
    /// resource file - contains assets and other things
    TBRS,
}

/// a header used across all `.tb__` files.
/// not serde, always encode with `to_bytes` so it stays fixed width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonHeader {
    /// the magic value of the file
    pub magic: MagicValue,
    /// the version of the file type, starts at 1
    pub version: u16,
    /// reserved for file type
    pub flags: u16,
    /// length of the header from the start of the file in bytes
    pub header_length: u32,
    /// reserved for file type
    pub reserved: u32,
    /// in bytes the length of the body after the header (file length is
    /// `header_length + body_length`)
    pub body_length: u64,
}

impl MagicValue {
    /// the 4 ascii bytes at the start of the file
    #[must_use]
    pub const fn bytes(&self) -> [u8; 4] {
        match self {
            Self::TBPK => *b"TBPK",
            Self::TBMN => *b"TBMN",
            Self::TBSG => *b"TBSG",
            Self::TBLC => *b"TBLC",
            Self::TBRS => *b"TBRS",
        }
    }

    /// the magic these 4 bytes spell, `None` if they aren't a terobit magic
    #[must_use]
    pub fn from_bytes(bytes: [u8; 4]) -> Option<Self> {
        [Self::TBPK, Self::TBMN, Self::TBSG, Self::TBLC, Self::TBRS]
            .into_iter()
            .find(|magic| magic.bytes() == bytes)
    }

    /// the magic as static str
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::TBPK => "TBPK",
            Self::TBMN => "TBMN",
            Self::TBSG => "TBSG",
            Self::TBLC => "TBLC",
            Self::TBRS => "TBRS",
        }
    }
}

impl std::fmt::Display for MagicValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// a file body that postcard couldn't encode
#[derive(Debug, Snafu)]
#[snafu(display("failed to postcard encode the body of a {magic} v{version} file ({body_type})"))]
pub struct EncodeError {
    magic: MagicValue,
    version: u16,
    body_type: &'static str,
    source: postcard::Error,
}

impl CommonHeader {
    /// create a new header from a magic value, version, and body length.
    /// currently, the flags and reserved are empty (0)
    #[must_use]
    pub const fn new(magic: MagicValue, version: u16, body_length: u64) -> Self {
        Self {
            magic,
            version,
            flags: 0,
            header_length: HEADER_LEN,
            reserved: 0,
            body_length,
        }
    }

    /// fixed width little endian. not postcard, which would varint the integers
    #[must_use]
    pub fn to_bytes(&self) -> [u8; HEADER_LEN as usize] {
        let mut out = [0u8; HEADER_LEN as usize];
        // note: not le because its a string lol not a number
        out[0..4].copy_from_slice(&self.magic.bytes());
        out[4..6].copy_from_slice(&self.version.to_le_bytes());
        out[6..8].copy_from_slice(&self.flags.to_le_bytes());
        out[8..12].copy_from_slice(&self.header_length.to_le_bytes());
        out[12..16].copy_from_slice(&self.reserved.to_le_bytes());
        out[16..24].copy_from_slice(&self.body_length.to_le_bytes());
        out
    }
}

/// encodes a whole file. the common header then the postcard encoded body
///
/// # Errors
///
/// Returns a [`EncodeError`] saying what failed.
pub fn encode_file<T: serde::Serialize>(
    magic: MagicValue,
    version: u16,
    body: &T,
) -> Result<(CommonHeader, Vec<u8>), EncodeError> {
    let body_bytes = postcard::to_allocvec(body).context(EncodeSnafu {
        magic,
        version,
        body_type: std::any::type_name::<T>(),
    })?;
    let header = CommonHeader::new(magic, version, body_bytes.len() as u64);

    let mut out = Vec::with_capacity(HEADER_LEN as usize + body_bytes.len());
    out.extend_from_slice(&header.to_bytes());
    out.extend_from_slice(&body_bytes);
    Ok((header, out))
}
