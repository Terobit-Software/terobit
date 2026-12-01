use std::{
    fmt::Write as _,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use ed25519_dalek::{Signer, SigningKey};
use runtime_consts::{
    integrity::INDEX,
    pack::{
        is_valid_chunk_size, DEFAULT_CHUNK_SIZE, HEADER_LEN, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN,
        MAX_SIGNATURE_LEN, MIN_CHUNK_SIZE, TBPK_CURRENT_VERSION, TOC_LEN, ZSTD_LEVEL,
    },
};
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use tracing::{debug, info, warn};

use crate::{
    module_imports::{check_module_imports, ModuleImportError},
    pack::{
        pack_digest,
        writers::chunker::{chunk_files, ChunkError, SideChunks},
        Certificate, CommonHeader, EncodeError, FileEntry, IndexRef, IndexV1, MagicValue,
        ManifestV1, Purpose, SignatureV1, Signed, TableOfContents, Target, TbManifest, TbPack,
        TbSignature,
    },
    ManifestLoadError, ManifestSideError, ManifestSource,
};

/// a signing key and certificate that can't be used together to sign packs
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PackSignerError {
    /// certificate is for `purpose` signing, but pack signing needs a
    /// `Purpose::Pack` certificate
    #[snafu(display(
        "certificate is for {purpose:?} signing, but pack signing needs a {:?} certificate",
        Purpose::Pack
    ))]
    WrongPurpose {
        /// the purpose found
        purpose: Purpose,
    },

    /// certificate public key `cert_key` doesn't match the signing key's public
    /// key `signing_key`, the certificate was issued for a different key
    #[snafu(display(
        "certificate public key {cert_key} doesn't match the signing key's public key {signing_key}, the certificate was issued for a different key"
    ))]
    KeyMismatch {
        /// the certified key
        cert_key: String,
        /// the signing key involved
        signing_key: String,
    },
}

/// a pack couldn't be configured, built or written
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PackWriterError {
    /// zstd level `level` is out of the range zstd supports, `min`..=`max`
    #[snafu(display("zstd level {level} is out of the range zstd supports, {min}..={max}"))]
    ZstdLevelOutOfRange {
        /// the compression level given
        level: i32,
        /// the smallest allowed
        min: i32,
        /// the largest allowed
        max: i32,
    },

    /// chunk size `chunk_size` isn't a power of two from `MIN_CHUNK_SIZE` to
    /// `MAX_CHUNK_SIZE`, readers would reject the pack
    #[snafu(display(
        "chunk size {chunk_size} isn't a power of two from {MIN_CHUNK_SIZE} to {MAX_CHUNK_SIZE}, readers would reject the pack"
    ))]
    InvalidChunkSize {
        /// the chunk size given
        chunk_size: u32,
    },

    /// pack writer couldn't load its source manifest
    #[snafu(display("pack writer couldn't load its source manifest"))]
    LoadManifest {
        /// the error underneath
        #[snafu(source(from(ManifestLoadError, Box::new)))]
        source: Box<ManifestLoadError>,
    },

    /// no manifest has been loaded yet, call `load_manifest` before building a
    /// pack
    #[snafu(display(
        "no manifest has been loaded yet, call `load_manifest` before building a pack"
    ))]
    NoManifest,

    /// failed to list the `target` files to pack
    #[snafu(display("failed to list the {target:?} files to pack"))]
    SideFiles {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(ManifestSideError, Box::new)))]
        source: Box<ManifestSideError>,
    },

    /// failed to read `target` module `id` at `path`
    #[snafu(display("failed to read {target:?} module `{id}` at `{}`", path.display()))]
    ReadModule {
        /// the side, client or server, being read or built
        target: Target,
        /// the id involved
        id: String,
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(crate::DevFileError, Box::new)))]
        source: Box<crate::DevFileError>,
    },

    /// `target` module `id` at `path` can't be packed
    #[snafu(display("{target:?} module `{id}` at `{}` can't be packed", path.display()))]
    ModuleImports {
        /// the side, client or server, being read or built
        target: Target,
        /// the id involved
        id: String,
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: ModuleImportError,
    },

    /// failed to chunk the `target` files from `root`
    #[snafu(display("failed to chunk the {target:?} files from `{}`", root.display()))]
    Chunk {
        /// the side, client or server, being read or built
        target: Target,
        /// the root key involved
        root: PathBuf,
        /// the error underneath
        #[snafu(source(from(ChunkError, Box::new)))]
        source: Box<ChunkError>,
    },

    /// `target` files haven't been chunked yet, `build_tbpk` chunks them before
    /// anything reads the chunks
    #[snafu(display(
        "{target:?} files haven't been chunked yet, `build_tbpk` chunks them before anything reads the chunks"
    ))]
    NotChunked {
        /// the side, client or server, being read or built
        target: Target,
    },

    /// failed to postcard encode the `target` index section
    #[snafu(display("failed to postcard encode the {target:?} index section"))]
    EncodeIndex {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        source: postcard::Error,
    },

    /// failed to build the `target` manifest
    #[snafu(display("failed to build the {target:?} manifest"))]
    BuildManifest {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(ManifestSideError, Box::new)))]
        source: Box<ManifestSideError>,
    },

    /// failed to encode the `target` manifest section
    #[snafu(display("failed to encode the {target:?} manifest section"))]
    EncodeManifest {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(EncodeError, Box::new)))]
        source: Box<EncodeError>,
    },

    /// failed to encode the `target` signature section
    #[snafu(display("failed to encode the {target:?} signature section"))]
    EncodeSignature {
        /// the side, client or server, being read or built
        target: Target,
        /// the error underneath
        #[snafu(source(from(EncodeError, Box::new)))]
        source: Box<EncodeError>,
    },

    /// `target` manifest section is `len` bytes, but the most a pack allows is
    /// `MAX_MANIFEST_LEN`
    #[snafu(display(
        "{target:?} manifest section is {len} bytes, but the most a pack allows is {MAX_MANIFEST_LEN}"
    ))]
    ManifestTooLarge {
        /// the side, client or server, being read or built
        target: Target,
        /// length in bytes
        len: u64,
    },

    /// `target` signature section is `len` bytes, but the most a pack allows is
    /// `MAX_SIGNATURE_LEN`
    #[snafu(display(
        "{target:?} signature section is {len} bytes, but the most a pack allows is {MAX_SIGNATURE_LEN}"
    ))]
    SignatureTooLarge {
        /// the side, client or server, being read or built
        target: Target,
        /// length in bytes
        len: u64,
    },

    /// no pack has been built yet, call `build_tbpk` before `write_tbpk_out`
    /// (writing to `path`)
    #[snafu(display(
        "no pack has been built yet, call `build_tbpk` before `write_tbpk_out` (writing to `{}`)",
        path.display()
    ))]
    NotBuilt {
        /// the path involved
        path: PathBuf,
    },

    /// `target` index section encoded to `actual` bytes, but the table of
    /// contents says `expected`, the pack would be corrupt
    #[snafu(display(
        "{target:?} index section encoded to {actual} bytes, but the table of contents says {expected}, the pack would be corrupt"
    ))]
    IndexLenMismatch {
        /// the side, client or server, being read or built
        target: Target,
        /// what was found
        actual: u64,
        /// what was expected
        expected: u64,
    },

    /// failed to create pack file `path`
    #[snafu(display("failed to create pack file `{}`", path.display()))]
    CreateOutput {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to write the `section` section (`len` bytes) to `path`
    #[snafu(display(
        "failed to write the {section} section ({len} bytes) to `{}`",
        path.display()
    ))]
    WriteSection {
        /// the section involved
        section: &'static str,
        /// length in bytes
        len: usize,
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to open the chunk spool file `spool` to copy the data section
    #[snafu(display("failed to open the chunk spool file `{}` to copy the data section", spool.display()))]
    OpenSpool {
        /// the spool file involved
        spool: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to copy the data section from spool file `spool` to `path`
    #[snafu(display(
        "failed to copy the data section from spool file `{}` to `{}`",
        spool.display(),
        path.display()
    ))]
    CopyData {
        /// the spool file involved
        spool: PathBuf,
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `target` data section copied `actual` bytes, but the table of contents
    /// says `expected`, the pack would be corrupt
    #[snafu(display(
        "{target:?} data section copied {actual} bytes, but the table of contents says {expected}, the pack would be corrupt"
    ))]
    DataLenMismatch {
        /// the side, client or server, being read or built
        target: Target,
        /// what was found
        actual: u64,
        /// what was expected
        expected: u64,
    },

    /// failed to flush pack file `path`
    #[snafu(display("failed to flush pack file `{}`", path.display()))]
    FlushOutput {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },
}

/// a pack signing key and the certificate the root key issued for it
pub struct PackSigner {
    key: SigningKey,
    cert: Certificate,
}

impl PackSigner {
    /// fails if the certificate isn't for packs or doesn't match the key
    ///
    /// # Errors
    ///
    /// Returns a [`PackSignerError`] saying what failed.
    pub fn new(key: SigningKey, cert: Certificate) -> Result<Self, PackSignerError> {
        ensure!(
            cert.purpose() == Purpose::Pack,
            WrongPurposeSnafu {
                purpose: cert.purpose()
            }
        );
        ensure!(
            cert.public_key() == key.verifying_key().as_bytes(),
            KeyMismatchSnafu {
                cert_key: hex(cert.public_key()),
                signing_key: hex(key.verifying_key().as_bytes()),
            }
        );
        debug!(
            "Created pack signer with public key {}",
            hex(key.verifying_key().as_bytes())
        );
        Ok(Self { key, cert })
    }

    /// signs exactly the bytes that get written, never a re-encoding of
    /// `parsed`
    pub fn sign(&self, manifest: &Signed<TbManifest>) -> SignatureV1 {
        let digest = pack_digest(&manifest.raw);
        let signature = self.key.sign(&digest).to_bytes();
        debug!(
            "Signed {} manifest bytes, digest {}",
            manifest.raw.len(),
            hex(&digest)
        );
        SignatureV1::new(self.cert.clone(), signature)
    }
}

/// builds a realm's client and server packs from its source manifest
pub struct PackWriter {
    tbpk: Option<TbPack>,
    chunk_size: u32,
    /// zstd level chunks are compressed at. defaults to the manifest version's
    /// pinned level
    zstd_level: Option<i32>,
    /// each side's chunks, indexed by `Target as usize`. filled by `build_tbpk`
    chunks: [Option<SideChunks>; 2],
    /// `None` writes an unsigned pack
    signer: Option<PackSigner>,
    manifest_source: Option<ManifestSource>,
}

impl Default for PackWriter {
    fn default() -> Self {
        Self {
            tbpk: None,
            chunk_size: DEFAULT_CHUNK_SIZE,
            zstd_level: Some(ZSTD_LEVEL),
            chunks: [None, None],
            signer: None,
            manifest_source: None,
        }
    }
}

impl PackWriter {
    /// a writer with the default chunk size and zstd level, unsigned
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// signs every pack it writes with `signer`
    #[must_use]
    pub fn with_signer(mut self, signer: PackSigner) -> Self {
        debug!("Pack writer will sign packs");
        self.signer = Some(signer);
        self
    }

    /// overrides the zstd level, `None` stores every chunk uncompressed.
    /// anything other than `ZSTD_LEVEL` makes chunk bytes and hashes differ
    /// from what the manifest version pins, so it's for testing speed and size
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] saying what failed.
    pub fn with_zstd_level(mut self, level: Option<i32>) -> Result<Self, PackWriterError> {
        match level {
            Some(level) => {
                let range = zstd::compression_level_range();
                ensure!(
                    range.contains(&level),
                    ZstdLevelOutOfRangeSnafu {
                        level,
                        min: *range.start(),
                        max: *range.end()
                    }
                );
                if level != ZSTD_LEVEL {
                    warn!(
                        "Pack writer zstd level is {level}, not the {ZSTD_LEVEL} pinned by manifest v1. \
                         Chunk bytes and hashes will differ from a release build of the same content, \
                         only use this to test speed and size"
                    );
                }
                debug!("Pack writer will compress chunks at zstd level {level}");
            }
            None => {
                warn!(
                    "Pack writer compression is off, every chunk is stored raw instead of at the \
                     zstd level {ZSTD_LEVEL} pinned by manifest v1. Packs will be bigger and chunk \
                     hashes will differ from a release build, only use this to test speed and size"
                );
            }
        }
        self.zstd_level = level;
        Ok(self)
    }

    /// overrides the chunk size. anything other than `DEFAULT_CHUNK_SIZE` makes
    /// chunk bytes and hashes differ from what the v1 pack tool writes, so
    /// it's for tests that need files to span chunks
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] saying what failed.
    pub fn with_chunk_size(mut self, chunk_size: u32) -> Result<Self, PackWriterError> {
        ensure!(
            is_valid_chunk_size(chunk_size),
            InvalidChunkSizeSnafu { chunk_size }
        );
        if chunk_size != DEFAULT_CHUNK_SIZE {
            warn!(
                "Pack writer chunk size is {chunk_size}, not the {DEFAULT_CHUNK_SIZE} the v1 pack tool writes. \
                 Chunk bytes and hashes will differ from a release build of the same content"
            );
        }
        self.chunk_size = chunk_size;
        Ok(self)
    }

    /// reads the source manifest at `path`
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] if the manifest can't be read or is
    /// invalid.
    pub fn load_manifest(&mut self, path: &Path) -> Result<(), PackWriterError> {
        debug!("Loading manifest from {}", path.display());
        let src = ManifestSource::from_path(path).context(LoadManifestSnafu)?;
        debug!("Asset paths are relative to {}", src.get_root().display());
        self.manifest_source = Some(src);
        Ok(())
    }

    const fn header(body_length: u64) -> CommonHeader {
        CommonHeader::new(MagicValue::TBPK, TBPK_CURRENT_VERSION, body_length)
    }

    /// the loaded source manifest
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] if no manifest was loaded.
    pub fn get_manifest_source(&self) -> Result<&ManifestSource, PackWriterError> {
        self.manifest_source.as_ref().context(NoManifestSnafu)
    }

    /// refuses the pack if any of one side's modules imports from an import
    /// module the host doesn't provide, so a bad module fails here instead of
    /// when a player loads it
    fn check_modules(&self, target: Target) -> Result<(), PackWriterError> {
        let source = self.get_manifest_source()?;
        let mut count = 0;
        for (id, path) in source.modules_for(target) {
            let wasm = crate::readers::dev_files::read(source.get_root(), path).context(
                ReadModuleSnafu {
                    target,
                    id,
                    path: source.get_root().join(path),
                },
            )?;
            let path = source.get_root().join(path);
            check_module_imports(&wasm).context(ModuleImportsSnafu {
                target,
                id,
                path: &path,
            })?;
            count += 1;
        }
        debug!("Checked the imports of {count} {target:?} modules");
        Ok(())
    }

    /// reads and compresses every file on one side, returns the file list it
    /// chunked
    fn chunk(&mut self, target: Target) -> Result<Vec<FileEntry>, PackWriterError> {
        self.check_modules(target)?;
        debug!("Chunking {target:?} files");
        let source = self.get_manifest_source()?;
        let files = source
            .get_side_files(target)
            .context(SideFilesSnafu { target })?;
        let root = source.get_root();
        let chunks = chunk_files(root, &files, self.chunk_size, self.zstd_level)
            .context(ChunkSnafu { target, root })?;

        debug!(
            "Chunked {} files into {} chunks for {target:?}",
            files.len(),
            chunks.entries.len()
        );
        if let Some(slot) = self.chunks.get_mut(target as usize) {
            *slot = Some(chunks);
        }
        Ok(files)
    }

    fn get_chunks(&self, target: Target) -> Result<&SideChunks, PackWriterError> {
        self.chunks
            .get(target as usize)
            .and_then(Option::as_ref)
            .context(NotChunkedSnafu { target })
    }

    fn get_index(&self, target: Target) -> Result<IndexV1, PackWriterError> {
        let chunks = self.get_chunks(target)?;
        let index = IndexV1 {
            chunk_size: self.chunk_size,
            chunks: chunks.entries.clone(),
            files: chunks.locations.clone(),
        };

        Ok(index)
    }

    /// the index section's bytes. the manifest's index hash is over exactly
    /// these
    fn encode_index(&self, target: Target) -> Result<Vec<u8>, PackWriterError> {
        postcard::to_allocvec(&self.get_index(target)?).context(EncodeIndexSnafu { target })
    }

    /// sections go header, toc, manifest, signature, index, data, with no gaps
    fn get_table_of_contents(
        &self,
        target: Target,
        manifest: &Signed<TbManifest>,
        signature: Option<&TbSignature>,
    ) -> Result<TableOfContents, PackWriterError> {
        let manifest_offset = u64::from(HEADER_LEN) + TOC_LEN;
        let manifest_len = manifest.raw.len() as u64;
        ensure!(
            manifest_len <= MAX_MANIFEST_LEN,
            ManifestTooLargeSnafu {
                target,
                len: manifest_len
            }
        );

        let signature_offset = manifest_offset + manifest_len;
        let signature_len =
            signature.map_or(0, |sig| u64::from(HEADER_LEN) + sig.header().body_length);
        ensure!(
            signature_len <= MAX_SIGNATURE_LEN,
            SignatureTooLargeSnafu {
                target,
                len: signature_len
            }
        );

        let index_offset = signature_offset + signature_len;
        let index_len = self.encode_index(target)?.len() as u64;

        let data_offset = index_offset + index_len;
        let data_len = self.get_chunks(target)?.data_len();

        debug!("{target:?} manifest section at {manifest_offset}, {manifest_len} bytes");
        debug!("{target:?} signature section at {signature_offset}, {signature_len} bytes");
        debug!("{target:?} index section at {index_offset}, {index_len} bytes");
        debug!("{target:?} data section at {data_offset}, {data_len} bytes");

        Ok(TableOfContents {
            manifest_offset,
            manifest_len,
            signature_offset,
            signature_len,
            index_offset,
            index_len,
            data_offset,
            data_len,
        })
    }

    /// needs the index built first, since the manifest holds its length and
    /// hash
    fn get_manifest(
        &self,
        target: Target,
        files: Vec<FileEntry>,
    ) -> Result<ManifestV1, PackWriterError> {
        let source = self.get_manifest_source()?;

        let index = self.encode_index(target)?;
        let index_ref = IndexRef {
            len: index.len() as u64,
            hash: blake3::derive_key(INDEX, &index),
        };
        debug!(
            "{target:?} index is {} bytes, hash {}",
            index_ref.len,
            hex(&index_ref.hash)
        );

        let manifest = source
            .get_v1_side(target, files, index_ref)
            .context(BuildManifestSnafu { target })?;
        debug!(
            "Built {target:?} manifest with {} files, {} assets, {} modules",
            manifest.files.len(),
            manifest.assets.len(),
            manifest.modules.len()
        );
        Ok(manifest)
    }

    fn get_signed_manifest(
        &self,
        target: Target,
        files: Vec<FileEntry>,
    ) -> Result<Signed<TbManifest>, PackWriterError> {
        let manifest = TbManifest::encode(self.get_manifest(target, files)?)
            .context(EncodeManifestSnafu { target })?;
        debug!(
            "Encoded {target:?} manifest to {} bytes",
            manifest.raw.len()
        );
        Ok(manifest)
    }

    fn get_signature(&self, manifest: &Signed<TbManifest>) -> Option<SignatureV1> {
        self.signer.as_ref().map(|signer| signer.sign(manifest))
    }

    fn get_tb_signature(
        &self,
        target: Target,
        manifest: &Signed<TbManifest>,
    ) -> Result<Option<TbSignature>, PackWriterError> {
        if self.signer.is_none() {
            warn!(
                "No signer set with `with_signer`, the {target:?} pack will be written without a \
                 signature section"
            );
        }
        self.get_signature(manifest)
            .map(TbSignature::new)
            .transpose()
            .context(EncodeSignatureSnafu { target })
    }

    /// builds `target`'s pack in memory: chunks its files, then writes the
    /// index, manifest and signature
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] saying which step failed.
    #[tracing::instrument(skip(self))]
    pub fn build_tbpk(&mut self, target: Target) -> Result<(), PackWriterError> {
        debug!("Building {target:?} pack");
        // the index comes from the chunks, and the manifest holds the index's
        // hash
        let files = self.chunk(target)?;

        // the signature covers the manifest's bytes, so the manifest has to
        // exist first
        let manifest = self.get_signed_manifest(target, files)?;
        let signature = self.get_tb_signature(target, &manifest)?;
        let toc = self.get_table_of_contents(target, &manifest, signature.as_ref())?;

        // the data section is last, so its end is the end of the file
        let body_length = toc.data_offset + toc.data_len - u64::from(HEADER_LEN);

        let tbpk = TbPack {
            header: Self::header(body_length),
            toc,
            index: self.get_index(target)?,
            manifest,
            signature,
        };

        self.tbpk = Some(tbpk);

        debug!(
            "Built {target:?} pack, {} bytes total",
            u64::from(HEADER_LEN) + body_length
        );
        Ok(())
    }

    /// writes the built pack to `path`, sections in toc order with no gaps
    ///
    /// # Errors
    ///
    /// Returns a [`PackWriterError`] saying what failed.
    #[tracing::instrument(skip(self), fields(path = %path.display()))]
    pub fn write_tbpk_out(&self, path: &Path) -> Result<(), PackWriterError> {
        let tbpk_value = self.tbpk.as_ref().context(NotBuiltSnafu { path })?;
        let toc = &tbpk_value.toc;
        let target = tbpk_value.manifest.parsed.body.target;
        let chunks = self.get_chunks(target)?;
        debug!("Writing {target:?} pack to {}", path.display());

        let index =
            postcard::to_allocvec(&tbpk_value.index).context(EncodeIndexSnafu { target })?;
        ensure!(
            index.len() as u64 == toc.index_len,
            IndexLenMismatchSnafu {
                target,
                actual: index.len() as u64,
                expected: toc.index_len
            }
        );

        let signature = match tbpk_value.signature.as_ref() {
            None => Vec::new(),
            Some(sig) => sig.to_bytes().context(EncodeSignatureSnafu { target })?,
        };

        let file = File::create(path).context(CreateOutputSnafu { path })?;
        let mut out = BufWriter::new(file);
        for (section, bytes) in [
            ("header", &tbpk_value.header.to_bytes()[..]),
            ("table of contents", &toc.to_bytes()),
            ("manifest", &tbpk_value.manifest.raw),
            ("signature", &signature),
            ("index", &index),
        ] {
            out.write_all(bytes).context(WriteSectionSnafu {
                section,
                len: bytes.len(),
                path,
            })?;
            debug!("Wrote {section} section, {} bytes", bytes.len());
        }

        let spool = chunks.data.path();
        let mut data = chunks.data.open().context(OpenSpoolSnafu { spool })?;
        let data_len = std::io::copy(&mut data, &mut out).context(CopyDataSnafu { spool, path })?;
        ensure!(
            data_len == toc.data_len,
            DataLenMismatchSnafu {
                target,
                actual: data_len,
                expected: toc.data_len
            }
        );
        debug!("Wrote data section, {data_len} bytes");
        out.flush().context(FlushOutputSnafu { path })?;

        info!(
            "Wrote {target:?} pack to {}: {} bytes, {} files, {} chunks, {}",
            path.display(),
            u64::from(HEADER_LEN) + tbpk_value.header.body_length,
            tbpk_value.manifest.parsed.body.files.len(),
            tbpk_value.index.chunks.len(),
            if tbpk_value.signature.is_some() {
                "signed"
            } else {
                "unsigned"
            }
        );
        Ok(())
    }
}

/// lowercase hex, for logging hashes and keys
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "test values are small, fixed fixtures"
)]
mod tests {
    use runtime_consts::pack::{TBMAN_CURRENT_VERSION, TBSIG_CURRENT_VERSION};
    use serde::de::DeserializeOwned;

    use super::*;
    use crate::pack::IndexV1;

    fn basic1() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/examples/source_to_tbpk/basic1/manifest.toml")
    }

    fn ok<T, E: std::error::Error>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(e) => panic!("{}", snafu::Report::from_error(&e)),
        }
    }

    fn section(file: &[u8], offset: u64, len: u64) -> &[u8] {
        file.get(offset as usize..(offset + len) as usize)
            .unwrap_or_else(|| {
                panic!(
                    "section {offset}..+{len} is outside the {} byte file",
                    file.len()
                )
            })
    }

    /// decodes exactly one `T`, with nothing left over
    fn decode<T: DeserializeOwned>(bytes: &[u8]) -> T {
        match postcard::take_from_bytes::<T>(bytes) {
            Ok((value, [])) => value,
            Ok((_, rest)) => panic!("{} trailing bytes", rest.len()),
            Err(e) => panic!("failed to decode {}: {e}", std::any::type_name::<T>()),
        }
    }

    /// a nested file: checks its header against its section length, then
    /// decodes the body
    fn decode_file<T: DeserializeOwned>(raw: &[u8], magic: MagicValue, version: u16) -> T {
        let Some((header, _)) = raw.split_first_chunk::<{ HEADER_LEN as usize }>() else {
            panic!("{magic} section is {} bytes", raw.len());
        };
        let header = ok(CommonHeader::read_checked(
            header,
            magic,
            version..=version,
            raw.len() as u64,
        ));
        decode(&raw[header.header_length as usize..])
    }

    /// writes `basic1` with the real writer, then reads every section back
    /// with the step 0 decoders and compares it with what the writer built
    fn round_trip(name: &str, target: Target, signer: Option<PackSigner>) {
        let mut writer = PackWriter::new();
        if let Some(signer) = signer {
            writer = writer.with_signer(signer);
        }
        ok(writer.load_manifest(&basic1()));
        ok(writer.build_tbpk(target));
        let path = std::env::temp_dir().join(format!(
            "terobit_writer_round_trip_{}_{name}.tbpk",
            std::process::id()
        ));
        ok(writer.write_tbpk_out(&path));
        let file = std::fs::read(&path);
        let _ = std::fs::remove_file(&path);
        let file = ok(file);

        let Some(built) = writer.tbpk.as_ref() else {
            panic!("build_tbpk left no pack");
        };

        let Some((header, rest)) = file.split_first_chunk::<{ HEADER_LEN as usize }>() else {
            panic!("pack is {} bytes", file.len());
        };
        let header = ok(CommonHeader::read_checked(
            header,
            MagicValue::TBPK,
            TBPK_CURRENT_VERSION..=TBPK_CURRENT_VERSION,
            file.len() as u64,
        ));
        assert_eq!(header, built.header);

        let Some((toc, _)) = rest.split_first_chunk::<{ TOC_LEN as usize }>() else {
            panic!("pack has no room for a table of contents");
        };
        let toc = TableOfContents::from_bytes(toc);
        assert_eq!(toc, built.toc);

        let manifest_raw = section(&file, toc.manifest_offset, toc.manifest_len);
        assert_eq!(manifest_raw, &built.manifest.raw[..]);
        let manifest: ManifestV1 =
            decode_file(manifest_raw, MagicValue::TBMN, TBMAN_CURRENT_VERSION);
        assert_eq!(manifest, built.manifest.parsed.body);
        assert_eq!(manifest.target, target);

        let signature_raw = section(&file, toc.signature_offset, toc.signature_len);
        match &built.signature {
            None => assert_eq!(signature_raw, b""),
            Some(sig) => {
                let decoded: SignatureV1 =
                    decode_file(signature_raw, MagicValue::TBSG, TBSIG_CURRENT_VERSION);
                assert_eq!(&decoded, sig.body());
            }
        }

        let index_raw = section(&file, toc.index_offset, toc.index_len);
        assert_eq!(manifest.index.len, toc.index_len);
        assert_eq!(manifest.index.hash, blake3::derive_key(INDEX, index_raw));
        let index: IndexV1 = decode(index_raw);
        assert_eq!(index, built.index);
        assert_eq!(index.files.len(), manifest.files.len());
    }

    #[test]
    fn unsigned_client_pack_reads_back() {
        round_trip("unsigned_client", Target::Client, None);
    }

    #[test]
    fn signed_server_pack_reads_back() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let root = SigningKey::from_bytes(&crate::pack::insecure_dev_root::DEV_ROOT_SEED);
        let cert =
            crate::pack::writers::certify(&root, Purpose::Pack, key.verifying_key().to_bytes());
        let signer = ok(PackSigner::new(key, cert));
        round_trip("signed_server", Target::Server, Some(signer));
    }
}
