# TODO

What's broken, what's missing, and what's out of date, with why each one matters and how
to do it. Items have ids (`B1`, `F3`, ...) so issues, PRs and other docs can point at them.
Tick an item or delete it in the PR that finishes it.

Last full review: 2026-10-24, on `feature/make_load_from_dev_work`. For how the pieces fit
together, see [ARCHITECTURE](docs/ARCHITECTURE.md).

## Where things stand

| area                         | state                                                                     |
|------------------------------|---------------------------------------------------------------------------|
| format docs (`docs/formats`) | detailed and mostly current, all versions still draft                     |
| manifest.toml loading        | works, validated, well tested                                             |
| pack writing (`cargo xtask pkgen`) | works, writes unsigned v1 archives                                        |
| pack reading                 | stub: only checks a file is at least 24 bytes                             |
| dev directory loading        | works: assets load by handle through `pack://`, only the reading side's entries |
| signing / licenses           | signing exists in the writer, no key loading, no verification             |
| client                       | opens an empty window. `--dev` loads a dev directory, nothing uses it yet |
| server, editor, sandbox      | not started (hello world or empty)                                        |
| tests                        | 69 pass in a default workspace run (`runtime_assets` 45), `client_dev` runs 10 with `--features dev` |
| CI                           | `cargo fmt --check` failed on this branch (one import order), fixed 2026-10-24 |

## 1. Not built yet

Roughly in the order they depend on each other.

- [ ] **F1. Read `.tbpk` archives.**
  Follow "reading a pack" in [tbpk v1](docs/formats/tbpk/v1.md#reading-a-pack).
  - Step 0 is done: `Deserialize` on the manifest, index and signature types (variant
    order pinned by tests), `TableOfContents::from_bytes`, `CommonHeader::read_checked` for
    the HEADER.md reading rules, and the `PackReadError` variants step 1 returns.
  - Step 1 is done: `TbpkArchive` (`readers/archive.rs`) opens a pack and checks the
    header, table of contents layout and limits, the manifest's common header and every
    tbman v1 rule except `realm_id`, then the index length, hash and every index rule.
    `read_file` and `read_range` read chunks with positional reads, hash them before
    decompressing, and decompress to exactly `raw_len`. Unsigned packs need the new
    `RuntimePackConfig::allow_unsigned` (dev builds and tests only). `read_pack` opens
    the archive and, since step 2, hands it to `PackRegistry`. Tested by round trips of `basic1` and a fixture with
    every file shape through the real writer, a test per rejection, and random corruption.
  - Left: verify the signature section (step 3, F2); it's read and kept but **not
    checked**, so until then any non-empty signature section is accepted even with
    `allow_unsigned` off, unless `require_verified_signature` (step 2) refuses it.
    Check `realm_id` once realms exist. Golden files from
    [VERSIONING](docs/formats/common/VERSIONING.md#golden-files).

- [ ] **F2. Signing keys and signature checks.**
  `PackSigner` can sign, but nothing loads a key (`xtask/src/pkgen.rs` has a TODO for it),
  nothing verifies a `.tbsig`, no root public keys are built in, and the revocation list
  has no format yet.

- [ ] **F3. Licenses (`.tblic`).**
  `LicenseV1` is a bare struct: no serde, no encode or decode, no check. The signed "last
  logged in user" record it depends on isn't defined anywhere
  ([tblic REF](docs/formats/tblic/REF.md#what-this-can-and-cant-stop)).

- [ ] **F4. Load packs without `--dev`.**
  - Done: normal mode loads `--pack-file` as the client side with `allow_dir_read` and
    `allow_unsigned` off and the new `require_verified_signature` on. The flag parsing is
    shared with dev mode (`client_dev/src/pack_file.rs`).
  - Left: signatures aren't verified (F2), so `require_verified_signature` makes normal
    mode refuse **every** pack until then. F2 replaces the flag with real verification.

- [ ] **F5. Server.** `terobit_server` prints "Hello, world!". See its
  [README](bins/terobit_server/README.md) for the plan.

- [ ] **F6. Module sandbox.** `runtime_sandbox` is an empty file and nothing depends on it.
  Modules are plain `.wasm` that may only import versioned `terobit_v1`, `terobit_v2`, ...
  host modules, with no WASI ([tbman v1 modules](docs/formats/tbman/v1.md#modules)). Pick a
  wasm runtime and define `terobit_v1`.

- [ ] **F7. Editor.** `terobit_editor` prints "Hello, world!". See its
  [README](bins/terobit_editor/README.md).

- [x] **F8. Async, positional reads in the asset reader.** `PackAssetReader::read` reads
  through `PackRegistry` on a blocking thread (`blocking::unblock`). Archives use
  positional reads and keep a capped LRU of verified chunks; no memory maps. The module
  loader still reads modules synchronously in its observer, once per pack load.

- [x] **F9. Folder loading.** `read_directory` and `is_directory` in `PackAssetReader`
  answer from the manifest's file list, for archives and dev directories.

- [ ] **F10. Configurable chunk size.** `PackWriter` always uses 1 MiB and has no setter.
  `MIN_CHUNK_SIZE` and `MAX_CHUNK_SIZE` are unused until the reader checks them (F1).

- [ ] **F11. Installed store.** The client's on-disk store (chunks by hash, partial updates)
  from [tbpk REF](docs/formats/tbpk/REF.md#installed).

## 2. Cleanup

- [ ] **C1. The chunker logs at `info!` for every file and every chunk.** 29 `info!` calls
  in `chunker.rs`, several per chunk. Packing the 4 files in `basic1` prints 365 lines, so
  a real game prints hundreds of thousands. Log levels are also fixed at INFO
  (`runtime_logging/src/lib.rs:128`, `:139`).
  - How: move per-file and per-chunk lines to `debug!` or `trace!`, keep the summaries at
    `info!`, add an `EnvFilter` so `RUST_LOG` works, and allow `debug!`/`trace!` in
    CONVENTIONS.

- [x] **C2. Fix the 16 compiler warnings in `runtime_assets`.** Mostly unused imports in
  `pack/writers/tbpk.rs`, plus `PackWriter::header`'s unused `target`, the unused
  `commands` in `read_pack`, and never-used methods like `ManifestSource::get_v1`.
  `cargo fix --lib -p runtime_assets` handles 11 of them.

- [ ] **C3. Encode the index once per build.** `encode_index` runs three times per pack
  (manifest, table of contents, write).

- [ ] **C4. Error names and messages.** `HandleError::UknownHandle` is misspelled, never
  used, and its message ends with a period (CONVENTIONS says no trailing period).
  `RegistryError` variants all start with `Failed` and say "realmid". `InvalidHandle` says
  "asset id" when the bad id is in a modules table.

- [ ] **C5. `ClientDevPlugin` panics if run flags are missing.** It calls
  `resource::<RuntimeFlags>()` (`client_dev/src/lib.rs:24`). Use `get_resource` and warn,
  like it already does for `RuntimePackConfig`.

- [ ] **C7. Rewrite `cargo xtask regen`** (`xtask/src/regen.rs`). Its module doc says it
  needs a rewrite. It also has no size class between 4 KiB and 256 KiB, the sizes that
  fill shared small-file chunks, unless you use `--type random`.

- [ ] **C8. `basic1_should_fail` copies 8.7 MB of assets it never reads.** It only tests that
  `self:cube.material` is rejected, which fails before any file is opened. Keep only its
  `manifest.toml`, or move the case into an inline test like the other manifest tests.

- [ ] **C9. Make the reader plugin tests check something.** The `handles_*` tests in
  `readers/plugin.rs` only prove nothing panics. Test `PackReader::read_pack` directly and
  assert on the error variant.

- [x] **C10. Remove or finish stubs.** `HeaderReader` (empty), `ManifestSource::get_v1`
  (never called), and the `// implemented` comments in `PackWriter`.

## 3. Tooling and CI

- [ ] **T1. Pin the Rust version.** `rust-toolchain.toml` lists targets but no `channel`, so
  every fresh machine downloads std for all five targets, and the compiler version depends
  on whatever `stable` is that day. Add `channel = "1.99.1"` (or the version you want) so
  local and CI builds match.

- [ ] **T2. Check macOS and Windows in CI.** CI only runs on Linux, but the toolchain targets
  macOS and Windows, and `runtime_logging` has code and tests that only compile on those.
  Add at least `cargo check` on `macos-latest` and `windows-latest`.

- [ ] **T3. Add clippy.** `cargo clippy --workspace --all-targets -- -D warnings` once C2 is
  done.

## 4. Docs to write

- [ ] Revocation list format ([INTEGRITY](docs/formats/common/INTEGRITY.md#revocation) says
  it gets its own doc).
- [ ] The signed "last logged in user" record (F3).
- [ ] The signed developer token that lets a released editor play a dev directory
  ([tbpk REF](docs/formats/tbpk/REF.md#dev-directory)).
- [ ] The `terobit_v1` host API for modules (F6).

## Later

- Use cargo-packager for distribution. Running the binary directly is fine for now.
