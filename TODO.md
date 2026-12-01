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
  - Step 3 is done (F2): the signature section is verified before the manifest is decoded.
  - Step 5 is done: golden files for every v1 format the reader decodes are in
    `tests/golden/v1` (an unsigned server pack, a dev-signed client pack, and its `.tbman`
    and `.tbsig`), each with a `.toml` of every value it decodes to, checked by
    `readers/golden_tests.rs`. Regenerate only while v1 is draft (see that file). The
    reader is fuzzed (`fuzz/`, targets `pack_open`, `pack_read`, `pack_sections`), and
    section bodies must be their canonical postcard encoding.
  - Left: check `realm_id` once realms exist.

- [ ] **F2. Signing keys and signature checks.**
  - Done (pack loading step 3): `TbpkArchive::open` verifies every signed pack, dev build
    or not (`readers/signature.rs`). It finds the root by `root_key_id`, checks the
    certificate's root signature, purpose and revocation, then the pack signature over the
    manifest bytes exactly as read, with `verify_strict` and weak keys refused. Each failure
    has its own `PackReadError` variant. `require_verified_signature` is gone;
    `allow_unsigned` stays for dev builds. `ROOT_PUBLIC_KEYS` (`runtime_consts::integrity`)
    holds the trusted roots. The insecure dev root (`pack::insecure_dev_root`, seed public
    on purpose) is only trusted after `RuntimePackConfig::set_trust_dev_root(true)`, which
    only exists with the `dev` feature and only `--dev` calls. `RevokedKeys` in
    `RuntimePackConfig` refuses signing and root keys. `cargo x keygen` makes dev-root
    certified keys, `cargo x pkgen --signing-key --certificate` signs with them.
  - Left:
    - **the real root key.** `ROOT_PUBLIC_KEYS` is empty, so normal mode refuses every pack
      until it's generated offline and added (see the doc comment on `ROOT_PUBLIC_KEYS`).
    - **the revocation list format** and fetching or caching it. `RevokedKeys` is only a
      hook, empty unless code sets it (the TODO in `readers/signature.rs` points here).
    - the common header's `reserved` field isn't checked on read, and neither the pack's
      header nor the signature section's header is signed, so those 4 bytes can change
      in a signed pack unnoticed. Harmless today (nothing reads them), but decide whether
      readers should reject non-zero `reserved` as HEADER.md's table says.
    - licenses (F3) will need `check_certificate` with `Purpose::License`; it returns
      `PackReadError` today, split its errors out when F3 needs them.

- [ ] **F3. Licenses (`.tblic`).**
  `LicenseV1` is a bare struct: no serde, no encode or decode, no check. The signed "last
  logged in user" record it depends on isn't defined anywhere
  ([tblic REF](docs/formats/tblic/REF.md#what-this-can-and-cant-stop)).

- [ ] **F4. Load packs without `--dev`.**
  - Done: normal mode loads `--pack-file` as the client side with `allow_dir_read` and
    `allow_unsigned` off, and trusts only `ROOT_PUBLIC_KEYS` (never the dev root, even in a
    dev build). Signatures are verified (F2). `--dev` loads dev directories, unsigned packs
    and packs signed under the dev root. The flag parsing is shared with dev mode
    (`client_dev/src/pack_file.rs`).
  - Hardened against hostile input: `RuntimeFlags::read` no longer panics on an argument
    that isn't valid unicode, a `--pack-file` that isn't a regular file (a fifo would block
    forever) is refused before opening, and dev directories never follow symlinks.
  - Left: `ROOT_PUBLIC_KEYS` is empty until the real root key is added (F2), so normal mode
    still refuses every pack, and says so in the error.
  - Open: handles have no length limit (they're map keys bounded by their manifest), and
    asset and module ids in an archive's manifest aren't checked as handles. Only valid
    handles can look them up, so an odd id is unreachable, but the reader could reject it.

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

- [x] **F10. Configurable chunk size.** `PackWriter::with_chunk_size` and `cargo x pkgen
  --chunk-size` take any size readers accept (`runtime_consts::pack::is_valid_chunk_size`,
  the one rule the writer, pkgen and reader share). Tested writing and reading at
  `MIN_CHUNK_SIZE`, the default and `MAX_CHUNK_SIZE`.

- [ ] **F11. Installed store.** The client's on-disk store (chunks by hash, partial updates)
  from [tbpk REF](docs/formats/tbpk/REF.md#installed).

- [ ] **F12. Physics.** `rapier3d` driven by `runtime_physics`, see
  [PHYSICS](docs/PHYSICS.md).
  - Step 0 is done: the spike (1,000 bodies, about 0.2 ms a step on average and the same
    hash every run), `runtime_consts::physics`, the `[physics]` table (tick rate and
    gravity) in `manifest.toml` and tbman v1, checked at load and again in the pack, and
    `PhysicsPlugin`, which keeps `PhysicsSettings` and `Time<Fixed>` in step with the
    loaded pack and runs an empty step in `FixedUpdate`.
  - Step 1 is done: the core simulation, host only. `PhysicsBody` and `PhysicsCollider`
    (checked when built), the `PhysicsWorld` resource, `SyncIn`, the step and `SyncOut` in
    `FixedUpdate` in spawn order, teleports on `Transform` writes, removal through
    observers, the four-tick cap on `Time<Virtual>`, and client-side interpolation.
    `rapier3d` is a dependency.
  - Step 2 is done: the pre-physics and post-physics module stages run once per tick in
    `FixedUpdate` (`SandboxSystems`), around the physics step (`RuntimeStageOrderPlugin`
    in `runtime_core`), and `FrameInfo` grew the tick fields (`tick`,
    `fixed_delta_secs`, `ticks_this_frame`, `overstep_fraction`; 48 bytes).
  - Step 3 is done: the ABI components `RigidBody` (6), `Collider` (7), `Velocity` (8),
    `ExternalForce` (9) and `ExternalImpulse` (10) in `terobit_v1_abi`, decoded through
    the host components' constructors (the sandbox depends on `runtime_physics`), with
    insert, remove, DIRECT and MIRROR; the host motion components `PhysicsVelocity`,
    `PhysicsExternalForce` and `PhysicsExternalImpulse` and a speed limit; the per-module
    body and collider caps (`STATUS_LIMIT_REACHED`); clamping SDK builders; and the
    `physics_cubes1` example.
  - Step 4 is done: `raycast`, `raycast_all`, `shapecast` and `overlap` on `PhysicsWorld`
    and as host calls (`QueryRequest` 80 bytes, `QueryHit` 40), read-only handles
    (`SlotState::Foreign`) for hits on entities the module doesn't own, read through
    `handle_get` and dropped with `handle_release`, despawn notices through the
    `ForeignHeld` marker, `STATUS_READ_ONLY_HANDLE`, the foreign handle and per-stage
    query caps, `terobit_v1::physics`, and a second module in `physics_cubes1`.
  - Step 5 is done: contact and sensor events. `report_events` on `Collider` (44 bytes)
    and `PhysicsCollider` turns on rapier's collision events; physics collects each
    tick's into `PhysicsWorld::contact_events`, sorted (stops first, then spawn order)
    and capped at `MAX_CONTACT_EVENTS_PER_TICK`, with a point and normal on solid
    starts. The sandbox routes them right before post-physics into per-module queues
    (`MAX_MODULE_CONTACT_NOTICES`), written before every stage as `ContactNotices`
    (6,156 bytes, 128 events of 48), with `other` as the module's own handle, a
    read-only handle or null. `terobit_v1::physics::contacts()`, the `sandbox_paths`
    fuzzer routing them, and a sensor zone and hopper contacts in `physics_cubes1`.
  - Step 6: mesh colliders (convex hulls and triangle meshes from pack assets).
  - Step 7: joints and character controllers.
  - Step 8 is done: hardening. A crowd check before every step (no collider reaches
    rapier's broad phase overlapping more than `MAX_COLLIDER_PAIRS` colliders its size or
    larger) and a count of rapier's pairs after it; bodies that come out of the step not
    finite or past `MAX_POSITION` removed instead of written; per-module caps lowered to
    1,024 bodies and 2,048 colliders with world caps four times that; a per-stage budget
    of colliders queries may reach; a step-time watchdog in the sandbox that warns, then
    poisons the dominant module. The `physics_ops` fuzz target, seed corpora from
    `physics_cubes1` for both physics targets, criterion benches (`runtime_physics`
    `physics`, `runtime_sandbox` `physics_tick`), the `hostile` example, a recorded
    full-stack scene that hashes the same in two runs and two processes, and
    `--physics-debug` collider wireframes in dev builds. See
    [PHYSICS](docs/PHYSICS.md#hostile-load).
  - Step 9: networking: the server running physics (F5) and clients showing its state.

## 2. Cleanup

- [x] **C1. The chunker logs at `info!` for every file and every chunk.** Per-file lines are
  now `debug!` and per-chunk lines `trace!` in the chunker, writer and reader, with one
  `info!` summary per pack written or opened. `runtime_logging` has an `EnvFilter`, so
  `RUST_LOG` works (default INFO), and CONVENTIONS allows `debug!`/`trace!`. Packing
  `basic1` prints 8 lines, down from 216.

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
