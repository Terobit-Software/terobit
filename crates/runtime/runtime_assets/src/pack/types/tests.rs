//! wire format tests: enum variant numbers, the table of contents layout, and
//! round trips of every body through the same encoders the pack writer uses

use runtime_consts::integrity::INDEX;
use runtime_consts::pack::{HEADER_LEN, TBMAN_CURRENT_VERSION, TBSIG_CURRENT_VERSION, TOC_LEN};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::pack::{
    Access, AssetEntry, Certificate, ChunkEntry, CommonHeader, Compression, FileEntry,
    FileLocation, IndexRef, IndexV1, MagicValue, ManifestV1, ModuleEntry, PhysicsV1, Purpose,
    SignatureV1, TableOfContents, Target, TbManifest, TbSignature,
};

fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    match postcard::to_allocvec(value) {
        Ok(bytes) => bytes,
        Err(e) => panic!("failed to encode {}: {e}", std::any::type_name::<T>()),
    }
}

/// decodes `bytes` as exactly one `T`, with nothing left over
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> T {
    match postcard::take_from_bytes::<T>(bytes) {
        Ok((value, [])) => value,
        Ok((_, rest)) => panic!(
            "{} left {} trailing bytes",
            std::any::type_name::<T>(),
            rest.len()
        ),
        Err(e) => panic!("failed to decode {}: {e}", std::any::type_name::<T>()),
    }
}

/// checks a whole file's header, then decodes its body
fn decode_file<T: DeserializeOwned>(raw: &[u8], magic: MagicValue, version: u16) -> T {
    let Some((header, body)) = raw.split_first_chunk::<{ HEADER_LEN as usize }>() else {
        panic!("{magic} file is {} bytes, shorter than a header", raw.len());
    };
    match CommonHeader::read_checked(header, magic, version..=version, raw.len() as u64) {
        Ok(_) => decode(body),
        Err(e) => panic!("{}", snafu::Report::from_error(&e)),
    }
}

/// the variant numbers the specs give. postcard writes the declaration index,
/// so reordering a variant would silently change the format
#[test]
fn enum_variants_encode_to_the_spec_numbers() {
    assert_eq!(encode(&Target::Client), [0]);
    assert_eq!(encode(&Target::Server), [1]);
    assert_eq!(encode(&Access::Free), [0]);
    assert_eq!(encode(&Access::Licensed), [1]);
    assert_eq!(encode(&Compression::None), [0]);
    assert_eq!(encode(&Compression::Zstd), [1]);
    assert_eq!(encode(&Purpose::Pack), [0]);
    assert_eq!(encode(&Purpose::License), [1]);
}

#[test]
fn enum_variants_decode_from_the_spec_numbers() {
    assert_eq!(decode::<Target>(&[0]), Target::Client);
    assert_eq!(decode::<Target>(&[1]), Target::Server);
    assert_eq!(decode::<Access>(&[0]), Access::Free);
    assert_eq!(decode::<Access>(&[1]), Access::Licensed);
    assert_eq!(decode::<Compression>(&[0]), Compression::None);
    assert_eq!(decode::<Compression>(&[1]), Compression::Zstd);
    assert_eq!(decode::<Purpose>(&[0]), Purpose::Pack);
    assert_eq!(decode::<Purpose>(&[1]), Purpose::License);
}

#[test]
fn unknown_enum_variants_are_rejected() {
    assert!(postcard::from_bytes::<Target>(&[2]).is_err());
    assert!(postcard::from_bytes::<Access>(&[2]).is_err());
    assert!(postcard::from_bytes::<Compression>(&[2]).is_err());
    assert!(postcard::from_bytes::<Purpose>(&[2]).is_err());
}

fn toc() -> TableOfContents {
    TableOfContents {
        manifest_offset: 88,
        manifest_len: 0x0102_0304_0506_0708,
        signature_offset: 3,
        signature_len: 4,
        index_offset: 5,
        index_len: 6,
        data_offset: 7,
        data_len: u64::MAX,
    }
}

#[test]
fn table_of_contents_round_trips() {
    assert_eq!(TableOfContents::from_bytes(&toc().to_bytes()), toc());
}

#[test]
fn table_of_contents_is_fixed_width_little_endian() {
    let bytes = toc().to_bytes();
    assert_eq!(bytes.len() as u64, TOC_LEN);
    assert_eq!(bytes[0..8], 88u64.to_le_bytes());
    assert_eq!(bytes[8..16], [8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(bytes[56..64], [0xff; 8]);
}

fn index() -> IndexV1 {
    IndexV1 {
        chunk_size: 1 << 20,
        chunks: vec![
            ChunkEntry {
                offset: 0,
                stored_len: 100,
                raw_len: 100,
                compression: Compression::None,
                hash: [1; 32],
            },
            ChunkEntry {
                offset: 100,
                stored_len: 40,
                raw_len: 1 << 20,
                compression: Compression::Zstd,
                hash: [2; 32],
            },
        ],
        files: vec![
            FileLocation {
                first_chunk: 0,
                offset_in_chunk: 0,
            },
            FileLocation {
                first_chunk: 1,
                offset_in_chunk: 17,
            },
        ],
    }
}

fn manifest(index_bytes: &[u8]) -> ManifestV1 {
    ManifestV1 {
        target: Target::Server,
        realm_id: u64::MAX,
        owner_id: 2,
        access: Access::Licensed,
        pack_version: 3,
        physics: PhysicsV1 {
            tick_rate: 240,
            gravity: [1.5, -100.0, -0.0],
        },
        files: vec![
            FileEntry {
                path: "a.png".into(),
                size: 100,
            },
            FileEntry {
                path: "modules/main.wasm".into(),
                size: u64::from(u32::MAX) + 1,
            },
        ],
        assets: vec![AssetEntry {
            id: "self:a".into(),
            file: 0,
        }],
        modules: vec![ModuleEntry {
            id: "self:main".into(),
            file: 1,
        }],
        index: IndexRef {
            len: index_bytes.len() as u64,
            hash: blake3::derive_key(INDEX, index_bytes),
        },
    }
}

#[test]
fn index_round_trips() {
    // the writer encodes the index with plain `postcard::to_allocvec`
    let bytes = encode(&index());
    assert_eq!(decode::<IndexV1>(&bytes), index());
}

#[test]
fn manifest_round_trips() {
    let body = manifest(&encode(&index()));
    let signed = match TbManifest::encode(body.clone()) {
        Ok(signed) => signed,
        Err(e) => panic!("{}", snafu::Report::from_error(&e)),
    };
    let decoded: ManifestV1 = decode_file(&signed.raw, MagicValue::TBMN, TBMAN_CURRENT_VERSION);
    assert_eq!(decoded, body);
}

#[test]
fn empty_manifest_round_trips() {
    let body = ManifestV1 {
        target: Target::Client,
        realm_id: 1,
        owner_id: 1,
        access: Access::Free,
        pack_version: 0,
        physics: PhysicsV1::default(),
        files: Vec::new(),
        assets: Vec::new(),
        modules: Vec::new(),
        index: IndexRef {
            len: 0,
            hash: [0; 32],
        },
    };
    let signed = match TbManifest::encode(body.clone()) {
        Ok(signed) => signed,
        Err(e) => panic!("{}", snafu::Report::from_error(&e)),
    };
    let decoded: ManifestV1 = decode_file(&signed.raw, MagicValue::TBMN, TBMAN_CURRENT_VERSION);
    assert_eq!(decoded, body);
}

fn signature_body() -> SignatureV1 {
    let cert = Certificate::new(Purpose::Pack, [3; 32], [4; 8], [5; 64]);
    SignatureV1::new(cert, [6; 64])
}

#[test]
fn signature_round_trips() {
    let raw = match TbSignature::new(signature_body()).and_then(|sig| sig.to_bytes()) {
        Ok(raw) => raw,
        Err(e) => panic!("{}", snafu::Report::from_error(&e)),
    };
    let decoded: SignatureV1 = decode_file(&raw, MagicValue::TBSG, TBSIG_CURRENT_VERSION);
    assert_eq!(decoded, signature_body());
}

#[test]
fn certificate_round_trips() {
    let cert = Certificate::new(Purpose::License, [7; 32], [8; 8], [9; 64]);
    assert_eq!(decode::<Certificate>(&encode(&cert)), cert);
}

/// postcard writes a varint length before a `serde_with::Bytes` array but not
/// before a plain one, so a certificate is 1 + (1 + 32) + (1 + 8) + (1 + 64)
/// bytes and a 32 byte hash is exactly 32. pinned so a derive change can't
/// move a byte
#[test]
fn fixed_size_arrays_encode_as_specified() {
    let cert = Certificate::new(Purpose::Pack, [3; 32], [4; 8], [5; 64]);
    let bytes = encode(&cert);
    assert_eq!(bytes.len(), 1 + 33 + 9 + 65);
    assert_eq!(bytes[..2], [0, 32]);

    let index_ref = IndexRef {
        len: 1,
        hash: [0xaa; 32],
    };
    assert_eq!(encode(&index_ref).len(), 1 + 32);
}

#[test]
fn truncated_bodies_are_rejected() {
    let bytes = encode(&index());
    for len in 0..bytes.len() {
        assert!(
            postcard::from_bytes::<IndexV1>(&bytes[..len]).is_err(),
            "decoded an index from the first {len} of {} bytes",
            bytes.len()
        );
    }
}
