//! golden files (docs/formats/common/VERSIONING.md#golden-files): sample v1
//! files committed under `tests/golden/v1`, each next to a `.toml` of every
//! value it must decode to. `golden_files_decode` decodes each one with the
//! real reader and compares every value
//!
//! v1 is a draft, so the files may be regenerated (VERSIONING.md: "while a
//! version is still draft, its golden files can be regenerated freely"):
//!
//! ```sh
//! cargo nextest run --cargo-profile ci -p runtime_assets --features writer \
//!     --run-ignored only regenerate_golden_files
//! ```
//!
//! once v1 is released, never regenerate them: a failing golden test then
//! means a decoder broke or a layout changed without a version bump

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::archive::{decode_exact, decode_manifest, hex, section_header};
use super::signature::verify_pack_signature;
use crate::pack::{CommonHeader, MagicValue, ManifestV1, SignatureV1, Target};
use crate::{RuntimePackConfig, TbpkArchive};
use runtime_consts::pack::{HEADER_LEN, TBMAN_CURRENT_VERSION, TBSIG_CURRENT_VERSION};

/// a golden `.tbpk`, which side it is, and whether it's signed
const PACKS: [(&str, Target, bool); 2] = [
    ("unsigned.server.tbpk", Target::Server, false),
    ("dev_signed.client.tbpk", Target::Client, true),
];
/// the signed pack's manifest and signature sections, as standalone files
const TBMAN: &str = "dev_signed.client.tbman";
const TBSIG: &str = "dev_signed.client.tbsig";

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/golden/v1")
}

fn read(name: &str) -> Vec<u8> {
    let path = golden_dir().join(name);
    match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) => panic!("failed to read golden file `{}`: {e}", path.display()),
    }
}

fn expected<T: for<'de> Deserialize<'de>>(name: &str) -> T {
    let text = String::from_utf8(read(&format!("{name}.toml"))).unwrap();
    match toml::from_str(&text) {
        Ok(value) => value,
        Err(e) => panic!("`{name}.toml` doesn't parse: {e}"),
    }
}

/// a config that reads both golden packs: unsigned allowed, dev root trusted
fn config() -> RuntimePackConfig {
    let mut config = RuntimePackConfig::default();
    config.set_allow_unsigned(true);
    config.set_trust_dev_root(true);
    config
}

// the values each file must decode to

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct HeaderExpect {
    magic: String,
    version: u16,
    flags: u16,
    header_length: u32,
    reserved: u32,
    body_length: u64,
}

impl HeaderExpect {
    fn of(bytes: &[u8]) -> Self {
        let header: &[u8; HEADER_LEN as usize] = bytes
            .first_chunk()
            .unwrap_or_else(|| panic!("{} bytes is shorter than a header", bytes.len()));
        let header = CommonHeader::from_bytes(header).unwrap();
        Self {
            magic: header.magic.to_string(),
            version: header.version,
            flags: header.flags,
            header_length: header.header_length,
            reserved: header.reserved,
            body_length: header.body_length,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct TocExpect {
    manifest_offset: u64,
    manifest_len: u64,
    signature_offset: u64,
    signature_len: u64,
    index_offset: u64,
    index_len: u64,
    data_offset: u64,
    data_len: u64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct ManifestExpect {
    header: HeaderExpect,
    target: String,
    realm_id: u64,
    owner_id: u64,
    access: String,
    pack_version: u32,
    tick_rate: u32,
    gravity: [f32; 3],
    index_len: u64,
    index_hash: String,
    files: Vec<FileEntryExpect>,
    assets: Vec<IdExpect>,
    modules: Vec<IdExpect>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct FileEntryExpect {
    path: String,
    size: u64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct IdExpect {
    id: String,
    file: u32,
}

impl ManifestExpect {
    fn of(raw: &[u8], manifest: &ManifestV1) -> Self {
        Self {
            header: HeaderExpect::of(raw),
            target: format!("{:?}", manifest.target),
            realm_id: manifest.realm_id,
            owner_id: manifest.owner_id,
            access: format!("{:?}", manifest.access),
            pack_version: manifest.pack_version,
            tick_rate: manifest.physics.tick_rate,
            gravity: manifest.physics.gravity,
            index_len: manifest.index.len,
            index_hash: hex(&manifest.index.hash),
            files: manifest
                .files
                .iter()
                .map(|f| FileEntryExpect {
                    path: f.path.clone(),
                    size: f.size,
                })
                .collect(),
            assets: manifest
                .assets
                .iter()
                .map(|a| IdExpect {
                    id: a.id.clone(),
                    file: a.file,
                })
                .collect(),
            modules: manifest
                .modules
                .iter()
                .map(|m| IdExpect {
                    id: m.id.clone(),
                    file: m.file,
                })
                .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct SignatureExpect {
    header: HeaderExpect,
    purpose: String,
    public_key: String,
    root_key_id: String,
    root_signature: String,
    signature: String,
}

impl SignatureExpect {
    fn of(raw: &[u8], signature: &SignatureV1) -> Self {
        let cert = signature.cert();
        Self {
            header: HeaderExpect::of(raw),
            purpose: format!("{:?}", cert.purpose()),
            public_key: hex(cert.public_key()),
            root_key_id: hex(cert.root_key_id()),
            root_signature: hex(cert.root_signature()),
            signature: hex(signature.signature()),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct IndexExpect {
    chunk_size: u32,
    chunks: Vec<ChunkExpect>,
    files: Vec<LocationExpect>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct ChunkExpect {
    offset: u64,
    stored_len: u32,
    raw_len: u32,
    compression: String,
    hash: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct LocationExpect {
    first_chunk: u32,
    offset_in_chunk: u32,
}

/// a file as read back: its size and plain blake3 hash
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct ContentExpect {
    path: String,
    size: u64,
    blake3: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct PackExpect {
    file_len: u64,
    header: HeaderExpect,
    toc: TocExpect,
    manifest: ManifestExpect,
    signature: Option<SignatureExpect>,
    index: IndexExpect,
    contents: Vec<ContentExpect>,
}

fn section(bytes: &[u8], offset: u64, len: u64) -> &[u8] {
    &bytes[offset as usize..(offset + len) as usize]
}

/// opens the pack with the real reader and reads every file back
fn describe_pack(path: &Path, target: Target) -> PackExpect {
    let bytes = std::fs::read(path).unwrap();
    let archive = match TbpkArchive::open(path, target, &config()) {
        Ok(archive) => archive,
        Err(e) => panic!("`{}`: {}", path.display(), snafu::Report::from_error(&e)),
    };
    let toc = archive.toc();
    let index = archive.index();
    PackExpect {
        file_len: bytes.len() as u64,
        header: HeaderExpect::of(&bytes),
        toc: TocExpect {
            manifest_offset: toc.manifest_offset,
            manifest_len: toc.manifest_len,
            signature_offset: toc.signature_offset,
            signature_len: toc.signature_len,
            index_offset: toc.index_offset,
            index_len: toc.index_len,
            data_offset: toc.data_offset,
            data_len: toc.data_len,
        },
        manifest: ManifestExpect::of(
            section(&bytes, toc.manifest_offset, toc.manifest_len),
            archive.manifest(),
        ),
        signature: archive.signature().map(|signature| {
            SignatureExpect::of(
                section(&bytes, toc.signature_offset, toc.signature_len),
                signature,
            )
        }),
        index: IndexExpect {
            chunk_size: index.chunk_size,
            chunks: index
                .chunks
                .iter()
                .map(|c| ChunkExpect {
                    offset: c.offset,
                    stored_len: c.stored_len,
                    raw_len: c.raw_len,
                    compression: format!("{:?}", c.compression),
                    hash: hex(&c.hash),
                })
                .collect(),
            files: index
                .files
                .iter()
                .map(|l| LocationExpect {
                    first_chunk: l.first_chunk,
                    offset_in_chunk: l.offset_in_chunk,
                })
                .collect(),
        },
        contents: archive
            .manifest()
            .files
            .iter()
            .map(|entry| {
                let content = archive.read_file(&entry.path).unwrap();
                ContentExpect {
                    path: entry.path.clone(),
                    size: content.len() as u64,
                    blake3: blake3::hash(&content).to_hex().to_string(),
                }
            })
            .collect(),
    }
}

/// decodes a standalone `.tbman` the way the pack reader does
fn describe_tbman(raw: &[u8], target: Target) -> ManifestExpect {
    let header = section_header(raw, MagicValue::TBMN, 1..=TBMAN_CURRENT_VERSION).unwrap();
    let body: ManifestV1 = decode_exact("manifest", &raw[header.header_length as usize..]).unwrap();
    let checked = decode_manifest(raw, target).unwrap();
    assert_eq!(body, checked);
    ManifestExpect::of(raw, &checked)
}

/// decodes and verifies a standalone `.tbsig` over its `.tbman`
fn describe_tbsig(raw: &[u8], manifest_raw: &[u8]) -> SignatureExpect {
    let header = section_header(raw, MagicValue::TBSG, 1..=TBSIG_CURRENT_VERSION).unwrap();
    let body: SignatureV1 =
        decode_exact("signature", &raw[header.header_length as usize..]).unwrap();
    let verified = match verify_pack_signature(raw, manifest_raw, &config()) {
        Ok(verified) => verified,
        Err(e) => panic!("{}", snafu::Report::from_error(&e)),
    };
    assert_eq!(body, verified);
    SignatureExpect::of(raw, &verified)
}

#[test]
fn golden_files_decode() {
    for (name, target, signed) in PACKS {
        let actual = describe_pack(&golden_dir().join(name), target);
        assert_eq!(actual.signature.is_some(), signed, "{name}");
        let expected: PackExpect = expected(name);
        assert_eq!(actual, expected, "{name} decodes to different values");
    }

    let manifest_raw = read(TBMAN);
    let tbman = describe_tbman(&manifest_raw, Target::Client);
    assert_eq!(tbman, expected::<ManifestExpect>(TBMAN), "{TBMAN}");

    let tbsig = describe_tbsig(&read(TBSIG), &manifest_raw);
    assert_eq!(tbsig, expected::<SignatureExpect>(TBSIG), "{TBSIG}");
}

#[test]
fn standalone_files_are_the_signed_packs_sections() {
    let pack = read(PACKS[1].0);
    let toc = expected::<PackExpect>(PACKS[1].0).toc;
    assert_eq!(
        section(&pack, toc.manifest_offset, toc.manifest_len),
        &read(TBMAN)[..]
    );
    assert_eq!(
        section(&pack, toc.signature_offset, toc.signature_len),
        &read(TBSIG)[..]
    );
}

#[test]
fn golden_files_stay_small() {
    for name in [PACKS[0].0, PACKS[1].0, TBMAN, TBSIG] {
        let len = read(name).len();
        assert!(
            len <= 4096,
            "`{name}` is {len} bytes, keep golden files a few KB"
        );
    }
}

/// writing the golden source again gives the same bytes, and regenerating
#[cfg(feature = "writer")]
mod regenerate {
    use super::*;
    use crate::pack::Purpose;
    use crate::pack::insecure_dev_root::DEV_ROOT_SEED;
    use crate::pack::writers::{PackSigner, PackWriter, certify};
    use ed25519_dalek::SigningKey;
    use runtime_consts::pack::MIN_CHUNK_SIZE;

    /// an empty wasm module
    const EMPTY_WASM: &[u8] = b"\0asm\x01\0\0\0";

    /// the golden source dev directory, written to a temp folder. every byte
    /// comes from here, so it's deterministic: compressible text spanning two
    /// 64 KiB chunks (zstd), noise that won't compress sharing a chunk with
    /// tiny files (stored), an empty file, a module, and shared, client and
    /// server entries
    fn source(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("terobit_golden_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let noise: Vec<u8> = (0..400)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let text: Vec<u8> = b"golden files pin the v1 layout. "
            .iter()
            .copied()
            .cycle()
            .take(80 * 1024)
            .collect();
        let files: [(&str, &[u8]); 7] = [
            ("client/hello.txt", b"hello from the client\n"),
            ("empty.txt", b""),
            ("modules/main.wasm", EMPTY_WASM),
            ("noise.bin", &noise),
            ("server/hello.txt", b"hello from the server\n"),
            ("text/golden.txt", &text),
            ("tiny.txt", b"t"),
        ];
        for (path, bytes) in files {
            let full = dir.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, bytes).unwrap();
        }
        std::fs::write(
            dir.join("manifest.toml"),
            "realm_id = 7\nowner_id = 9\npack_version = 3\naccess = \"free\"\n\
             [physics]\ntick_rate = 120\ngravity = [0.5, -20.0, 0.25]\n\
             [assets]\n\
             \"self:text\" = \"text/golden.txt\"\n\
             \"self:noise\" = \"noise.bin\"\n\
             \"self:empty\" = \"empty.txt\"\n\
             \"self:tiny\" = \"tiny.txt\"\n\
             [client.assets]\n\"self:hello\" = \"client/hello.txt\"\n\
             [server.assets]\n\"self:hello\" = \"server/hello.txt\"\n\
             [client.modules]\n\"self:main\" = \"modules/main.wasm\"\n\
             [server.modules]\n\"self:main\" = \"modules/main.wasm\"\n",
        )
        .unwrap();
        dir
    }

    /// builds one golden pack's bytes from the source
    fn build(source: &Path, target: Target, signed: bool) -> Vec<u8> {
        let mut writer = PackWriter::new().with_chunk_size(MIN_CHUNK_SIZE).unwrap();
        if signed {
            let key = SigningKey::from_bytes(&[0x60; 32]);
            let root = SigningKey::from_bytes(&DEV_ROOT_SEED);
            let cert = certify(&root, Purpose::Pack, key.verifying_key().to_bytes());
            writer = writer.with_signer(PackSigner::new(key, cert).unwrap());
        }
        writer.load_manifest(&source.join("manifest.toml")).unwrap();
        writer.build_tbpk(target).unwrap();
        let out = source.join(format!("{target:?}.tbpk"));
        writer.write_tbpk_out(&out).unwrap();
        std::fs::read(out).unwrap()
    }

    fn assert_reads_back_source(pack: &Path, target: Target, source: &Path) {
        let described = describe_pack(pack, target);
        for content in &described.contents {
            let bytes = std::fs::read(source.join(&content.path)).unwrap();
            assert_eq!(
                content.blake3,
                blake3::hash(&bytes).to_hex().to_string(),
                "`{}`",
                content.path
            );
        }
    }

    /// the writer still produces the committed bytes. if this fails on
    /// purpose while v1 is draft (a writer or zstd change), regenerate
    #[test]
    fn writer_reproduces_the_golden_packs() {
        let source = source("reproduce");
        for (name, target, signed) in PACKS {
            assert!(
                build(&source, target, signed) == read(name),
                "`{name}` built again differs from the committed golden file"
            );
        }
        let _ = std::fs::remove_dir_all(source);
    }

    /// rewrites every golden file and its expected values. only allowed
    /// while v1 is draft, see the module docs
    #[test]
    #[ignore = "rewrites tests/golden/v1, run by hand while v1 is draft"]
    fn regenerate_golden_files() {
        let source = source("regenerate");
        let dir = golden_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
        let write_toml = |name: &str, value: &dyn erased::Toml| {
            write(
                &format!("{name}.toml"),
                format!(
                    "# what `{name}` must decode to. generated by regenerate_golden_files\n\
                     # in runtime_assets/src/readers/golden_tests.rs, never edit by hand\n\n{}",
                    value.to_toml()
                )
                .as_bytes(),
            );
        };

        for (name, target, signed) in PACKS {
            let bytes = build(&source, target, signed);
            write(name, &bytes);
            let path = dir.join(name);
            assert_reads_back_source(&path, target, &source);
            write_toml(name, &describe_pack(&path, target));
        }

        let pack = read(PACKS[1].0);
        let toc = describe_pack(&dir.join(PACKS[1].0), Target::Client).toc;
        let manifest_raw = section(&pack, toc.manifest_offset, toc.manifest_len).to_vec();
        let signature_raw = section(&pack, toc.signature_offset, toc.signature_len).to_vec();
        write(TBMAN, &manifest_raw);
        write_toml(TBMAN, &describe_tbman(&manifest_raw, Target::Client));
        write(TBSIG, &signature_raw);
        write_toml(TBSIG, &describe_tbsig(&signature_raw, &manifest_raw));

        let _ = std::fs::remove_dir_all(source);
    }

    /// serializes any of the expect structs as toml
    mod erased {
        pub trait Toml {
            fn to_toml(&self) -> String;
        }

        impl<T: serde::Serialize> Toml for T {
            fn to_toml(&self) -> String {
                match toml::to_string_pretty(self) {
                    Ok(text) => text,
                    Err(e) => panic!("failed to write expected values: {e}"),
                }
            }
        }
    }
}
