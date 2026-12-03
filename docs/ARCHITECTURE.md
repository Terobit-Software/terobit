# Architecture

How the pieces of this repo fit together, why they're built this way, and how far along
each one is. Exact file layouts live in [formats](formats/README.md). Open work lives in
[TODO](../TODO.md), and items below link to it by id (`B1`, `F1`, ...).

## The big picture

A **realm** is one game. A developer writes it as a **dev directory**: a `manifest.toml`
plus the files it lists. Publishing turns it into two **packs**, one for players and one
for whoever hosts the game.

```
dev directory (manifest.toml + files)
   |
   |  cargo xtask pkgen                                     working
   v
<realm_id>-<pack_version>.client.tbpk    .server.tbpk       unsigned
   |
   |  platform checks and signs (not in this repo)          not built
   v
terobit_client loads the client pack                        reads, refuses until F2
terobit_server loads the server pack                        F5
```

During development the client skips packing and reads the dev directory directly with
`--dev --pack-file <dir>`. `--dev` only exists in builds with the `dev` cargo feature, so a
release build can't read a dev directory.

## Binaries

| binary                                          | what it is                                     | state              |
|-------------------------------------------------|------------------------------------------------|--------------------|
| [terobit_client](../bins/terobit_client/README.md) | the game client players run                  | empty window       |
| [terobit_server](../bins/terobit_server/README.md) | runs server packs, hosts players             | hello world        |
| [terobit_editor](../bins/terobit_editor/README.md) | client plus tools, replaces `--dev` and pkgen | hello world       |
| [xtask](../xtask/README.md)                      | `cargo xtask`: `run client`, `runbuild client`, `pkgen`, `regen` | working   |

## Crates

`crates/runtime` holds crates any binary can use. `crates/client` holds crates only the
client uses (`crates/server` and `crates/editor` will follow the same pattern).

| crate               | what it does                                                                 |
|---------------------|------------------------------------------------------------------------------|
| `runtime_core`      | every Bevy plugin group the runtime uses: `RuntimeCorePlugins` (task pools, time, transforms, states, the asset server, run flags, the pack reader and the sandbox; add it first) plus window, render, ui, input, scene, animation, audio and picking, one module each |
| `runtime_assets`    | everything about packs: format types, `manifest.toml` loading, the pack writer, the pack reader and the asset registry. See its [README](../crates/runtime/runtime_assets/README.md) |
| `runtime_consts`    | dependency free, `no_std` constants: pack format limits and versions, integrity contexts, wasm time budgets and memory limit, and the runtime tools' log names and paths |
| `runtime_run_flags` | turns `--flag value value --other` into the `RuntimeFlags` resource         |
| `runtime_logging`   | terminal and daily log file output, plus a panic hook that logs panics       |
| `runtime_sandbox`   | runs wasm modules: loading, update stages and the host `log` function. See [Modules](#modules) (F6) |
| `client_consts`     | dependency free, `no_std` client constants: run flag names, the client's log names, binary name and output folder |
| `client_dev`        | the client's `--pack-file` handling in both modes, and `--dev`, which is compiled only with its `dev` feature (which also turns on `runtime_assets/dev`, the only way to trust the dev root) |

### Why the plugin groups share a crate

`runtime_core` holds every Bevy plugin group the runtime uses and turns on all the Bevy
features they need, so any binary that depends on it compiles the renderer and windowing.
The future server will need those feature-gated before it can build on `runtime_core`
alone.

### Plugin order

The client adds plugin groups in this order: core, input, scene, window, render, ui,
animation, audio, picking, then client plugins.

- core goes first because window, render and scene all need the `AssetServer`
- render goes after window, and ui after render
- client plugins go last because they read resources the runtime adds (`RuntimeFlags`,
  `RuntimePackConfig`)
- inside core, `RuntimePackReaderPlugin` comes before `AssetPlugin`, because Bevy only
  accepts the `pack://` asset source it registers before `AssetPlugin` is added

## Building a pack

This part works. `PackWriter` in `runtime_assets::pack::writers` does it, and
`cargo xtask pkgen` drives it.

1. `load_manifest` parses `manifest.toml` and checks ids, handles and every path against
   the
   [path rules](formats/common/CONVENTIONS.md#paths-inside-a-pack)
2. `build_tbpk(target)`, once per side:
   1. collect that side's files: shared `[assets]` plus `[client.*]` or `[server.*]`,
      sorted by path, with sizes read from disk. Every dev directory file is opened through
      `readers/dev_files.rs`, which refuses symlinks anywhere in the path and anything that
      isn't a regular file, so an uploaded directory can't pull files from outside itself
      into a signed pack
   2. chunk them (see [writing chunks](formats/tbpk/v1.md#writing-chunks)). Chunk bytes go
      to a temp spool file, so memory stays around one chunk however big the pack is
   3. encode the index and hash it
   4. build and encode the manifest, which holds the index hash
   5. sign the manifest bytes if a `PackSigner` was given (`cargo x pkgen --signing-key
      --certificate`, keys from `cargo x keygen`)
   6. lay out the table of contents
3. `write_tbpk_out(path)` writes the header, table of contents, manifest, signature and
   index, then copies the data section from the spool file

## Loading a pack

What happens when you run `terobit_client --pack-file <path>`:

1. `RuntimeRunFlagsPlugin` stores the command line in `RuntimeFlags`
2. `ClientDevPlugin` sets `RuntimePackConfig` for the mode, then triggers
   `LoadPackFileEvent` with the first `--pack-file` path as the client side
   - normal mode: `allow_dir_read` and `allow_unsigned` off, and only `ROOT_PUBLIC_KEYS`
     trusted. That list is empty until the real root key is added (F2), so **normal mode
     refuses every pack** for now, and the error says why
   - `--dev` (builds with `--features dev`): dev directories and unsigned packs load, and
     the insecure dev root is trusted too. Signed packs are still verified
3. `RuntimePackReaderPlugin`'s observer calls `PackReader::read_pack`
   - a directory: parses and validates `manifest.toml`, then puts the shared and
     `[client.*]` entries in `PackRegistry`. Files are read through `dev_files`, so a
     symlink is never followed
   - anything else that isn't a regular file (a pipe, socket or device) is refused before
     it's opened, so a bad `--pack-file` can't hang the client
   - a file: `TbpkArchive::open` checks the header and table of contents, reads the
     manifest section into memory, verifies the signature over exactly those bytes
     (`readers/signature.rs`: root by key id, certificate root signature, `Pack` purpose,
     `RevokedKeys`, then the pack signature, all `verify_strict`), and only then decodes
     the manifest and checks its rules, then the index and its hash
     ([tbpk v1](formats/tbpk/v1.md#reading-a-pack)). The archive goes in `PackRegistry`.
     Nothing is read from the data section yet
   - either way the registry's previous pack is replaced whole, and `PackReadEvent` fires
4. `runtime_sandbox` hears `PackReadEvent` and loads every module with
   `PackRegistry::read_module`, checks its imports on the bytes it will compile, and
   instantiates it
5. game code calls `PackAssets::load::<T>(&"self:cube".parse()?)`, which looks the handle up
   in the registry and loads `pack://meshes/mesh.obj`. The `pack://` reader only serves
   files the loaded side declares, so a client can't read server files even in dev.
   Folders (`load_folder`) are answered from the same file list

Every section body is decoded with `postcard::take_from_bytes`, must fill its section,
and must be its own canonical encoding (it's encoded again and compared), so one value
has exactly one byte string. The reader logs one `info!` line per pack it opens, and
per-section detail at `debug!` (`RUST_LOG=runtime_assets=debug`).

Reading a file from an archive (`TbpkArchive::read_file`):

- `PackAssetReader` runs it on a blocking thread (`blocking::unblock`), so positional
  reads, hashing and decompression never stall Bevy's async executor
- each chunk the file touches is read once with a positional read, hash checked in
  memory, then decompressed into exactly `raw_len` bytes
- the output buffer starts at one chunk at most and grows only as verified chunks are
  appended, so a file size the manifest claims can't make the reader reserve memory
  for bytes it hasn't verified
- chunks a read only used part of (shared by small files) go in a per-archive LRU of
  verified chunks, capped at `CHUNK_CACHE_BYTES` (64 MiB), so the next small file in that
  chunk isn't read or decompressed again. A failed chunk is never cached
- a read holds its own handle on the pack, so a pack swapped in mid-read can't mix two
  packs' bytes. Assets Bevy already loaded stay in Bevy's own cache after a swap

Tested three ways besides unit tests: golden files (`tests/golden/v1`, checked by
`readers/golden_tests.rs`), cargo-fuzz targets (`fuzz/`, harness in `readers/fuzz.rs`)
that check every successful read against an independent re-read of the chunks, and
random corruption tests. Tests and fuzzing open packs from memory
(`TbpkArchive::open_bytes`, only compiled for them); every check after the positional
read is the same code as for a file.

Still to come: the real root key and revocation list (F2), and the license check (F3).

## Modules

`runtime_sandbox` runs each module in its own wasmtime store, with its memory capped at
`WASM_MEMORY_LIMIT`. Modules are untrusted, so a module that misbehaves is stopped, never
a panic. The ABI lives in `terobit_v1_abi`, the Rust SDK in `terobit_v1`.

1. load: check the module only imports from `terobit_v1`, compile, instantiate, and run
   `main` under `MAIN_WASM_BUDGET`
2. every frame: post-render for the frame before (in `First`), then pre-physics and
   post-physics once per fixed tick (0 to 4 times, in `FixedUpdate`), then pre-render
   (in `Update`). A module that doesn't export a stage is skipped for it
3. a module that traps is poisoned and never called again, not even in the rest of the
   frame's ticks

Every call into a module (each stage call and instantiation) gets a fresh
`WASM_CYCLE_BUDGET` deadline, a trap guard per call rather than a frame budget.

The only host function is `terobit_v1::log`, which logs a UTF-8 message from guest memory.

## Why it's built this way

Short versions. The format docs have the full reasoning.

- **Chunked packs with an index.** Reading one file never reads the whole pack, memory is
  bounded by the chunk size, and an update only downloads chunks that changed.
  ([tbpk REF](formats/tbpk/REF.md))
- **Chunks hashed as stored.** The hash is checked before zstd sees the bytes, so a
  malicious pack can't feed crafted input to the decompressor.
  ([integrity](formats/common/INTEGRITY.md#hashing))
- **postcard bodies, fixed width header and table of contents.** postcard is compact and
  needs no hand-written parser. The fixed parts let a reader seek before decoding
  anything. ([conventions](formats/common/CONVENTIONS.md#body-encoding))
- **Separate client and server packs.** Server assets and code never reach players,
  unless the realm allows p2p or offline play.
  ([tbpk REF](formats/tbpk/REF.md#client-and-server-packs))
- **Everything checks offline, nothing carries a date.** An offline machine's clock can't
  be trusted. Revocation, not expiry, stops a leaked key.
  ([integrity](formats/common/INTEGRITY.md#no-expiry-dates))
- **Strict path rules.** Every path means the same file on Windows, macOS and Linux, and no
  path can escape the pack. Loosening the rules later breaks nothing, tightening would.
  ([conventions](formats/common/CONVENTIONS.md#paths-inside-a-pack))
- **One implementation of the format.** The writer and reader live in the same crate, so
  the format is only implemented once. ([tbpk REF](formats/tbpk/REF.md#building))
