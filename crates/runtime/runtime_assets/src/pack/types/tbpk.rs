use runtime_consts::pack::TOC_LEN;

use crate::pack::{CommonHeader, TbManifest, TbSignature};

/// [`TOC_LEN`] as a byte array length
#[allow(clippy::cast_possible_truncation, reason = "64 fits every usize")]
pub const TOC_BYTES: usize = TOC_LEN as usize;

/// a `.tbpk` archive, everything except the data section, which is read chunk
/// by chunk
pub struct TbPack {
    /// the common header, magic `TBPK`
    pub header: CommonHeader,
    /// where each section is in the file
    pub toc: TableOfContents,
    /// the manifest section, a complete `.tbman` file
    pub manifest: Signed<TbManifest>,
    /// the signature section, a complete `.tbsig` file, `None` if unsigned
    pub signature: Option<TbSignature>,
    /// the index section
    pub index: IndexV1,
}

/// a section a signature covers. `raw` is exactly what is on disk and what gets
/// signed or verified, never re-encode `parsed` to check a signature. readers
/// decode `parsed` only after `raw` verifies
pub struct Signed<T> {
    /// the bytes as they are on disk
    pub raw: Vec<u8>,
    /// what `raw` decodes to
    pub parsed: T,
}

/// fixed width little endian, right after the common header. offsets are from
/// the start of the file
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOfContents {
    /// where the manifest section starts
    pub manifest_offset: u64,
    /// the manifest section's length
    pub manifest_len: u64,
    /// where the signature section starts
    pub signature_offset: u64,
    /// the signature section's length, 0 if unsigned
    pub signature_len: u64,
    /// where the index section starts
    pub index_offset: u64,
    /// the index section's length
    pub index_len: u64,
    /// where the data section starts
    pub data_offset: u64,
    /// the data section's length
    pub data_len: u64,
}

impl TableOfContents {
    /// fixed width little endian, fields in declaration order
    #[must_use]
    pub fn to_bytes(&self) -> [u8; TOC_BYTES] {
        let fields = [
            self.manifest_offset,
            self.manifest_len,
            self.signature_offset,
            self.signature_len,
            self.index_offset,
            self.index_len,
            self.data_offset,
            self.data_len,
        ];

        let mut out = [0u8; TOC_BYTES];
        for (word, field) in out.as_chunks_mut::<8>().0.iter_mut().zip(fields) {
            *word = field.to_le_bytes();
        }
        out
    }

    /// the reverse of `to_bytes`. every bit pattern is a table, so this can't
    /// fail; the reader checks the offsets and limits afterwards
    #[must_use]
    pub fn from_bytes(bytes: &[u8; TOC_BYTES]) -> Self {
        let words = bytes.as_chunks::<8>().0;
        // `TOC_BYTES` holds exactly the 8 fields read here
        let field = |i: usize| words.get(i).copied().map_or(0, u64::from_le_bytes);
        Self {
            manifest_offset: field(0),
            manifest_len: field(1),
            signature_offset: field(2),
            signature_len: field(3),
            index_offset: field(4),
            index_len: field(5),
            data_offset: field(6),
            data_len: field(7),
        }
    }
}

/// the index section, postcard encoded. its length and hash are in the signed
/// manifest
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct IndexV1 {
    /// most raw bytes a chunk can hold. 1 mib when written by the v1 tool,
    /// readers accept any power of two from 64 kib to 16 mib
    pub chunk_size: u32,
    /// in data section order
    pub chunks: Vec<ChunkEntry>,
    /// same length and order as the manifest's `files`
    pub files: Vec<FileLocation>,
}

/// one chunk of the data section
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ChunkEntry {
    /// where the stored bytes start, from the start of the data section
    pub offset: u64,
    /// bytes in the data section
    pub stored_len: u32,
    /// bytes after decompression, 1 to `chunk_size`
    pub raw_len: u32,
    /// how the stored bytes are compressed
    pub compression: Compression,
    /// hash(CHUNK, stored bytes), see integrity
    pub hash: [u8; 32],
}

/// postcard encodes the variant index, so the declaration order is the wire
/// format: `None` = 0, `Zstd` = 1
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// stored bytes are the raw bytes. `stored_len` equals `raw_len`
    None = 0,
    /// zstd, version and level pinned by the manifest version
    Zstd = 1,
}

/// where a file's bytes start in the data section
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileLocation {
    /// the chunk the file starts in
    pub first_chunk: u32,
    /// where the file starts in that chunk's raw bytes
    pub offset_in_chunk: u32,
}
