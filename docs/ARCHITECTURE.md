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
terobit_client loads the client pack                        F1, F4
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
| `runtime_core`      | every Bevy plugin group the runtime uses: `RuntimeCorePlugins` (task pools, time, transforms, states, the asset server, run flags, the pack reader; add it first) plus window, render, ui, input, scene, animation, audio and picking, one module each |
| `runtime_assets`    | everything about packs: format types, `manifest.toml` loading, the pack writer, the pack reader and the asset registry. See its [README](../crates/runtime/runtime_assets/README.md) |
| `runtime_consts`    | dependency free, `no_std` constants: pack format limits and versions, integrity contexts, wasm fuel, and the runtime tools' log names and paths |
| `runtime_run_flags` | turns `--flag value value --other` into the `RuntimeFlags` resource         |
| `runtime_logging`   | terminal and daily log file output, plus a panic hook that logs panics       |
| `runtime_sandbox`   | runs wasm scripts: loading, update stages, the command buffer and per-script entity handles. See [Scripts](#scripts) (F6) |
| `client_consts`     | dependency free, `no_std` client constants: run flag names, the client's log names, binary name and output folder |
| `client_dev`        | the client's `--dev` and `--pack-file` handling, compiled only with its `dev` feature |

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
   the [path rules](formats/common/CONVENTIONS.md#paths-inside-a-pack)
2. `build_tbpk(target)`, once per side:
   1. collect that side's files: shared `[assets]` plus `[client.*]` or `[server.*]`,
      sorted by path, with sizes read from disk
   2. chunk them (see [writing chunks](formats/tbpk/v1.md#writing-chunks)). Chunk bytes go
      to a temp spool file, so memory stays around one chunk however big the pack is
   3. encode the index and hash it
   4. build and encode the manifest, which holds the index hash
   5. sign the manifest bytes if a `PackSigner` was given (none is yet, F2)
   6. lay out the table of contents
3. `write_tbpk_out(path)` writes the header, table of contents, manifest, signature and
   index, then copies the data section from the spool file

## Loading a pack

What happens today when you run `terobit_client --dev --pack-file <dir>`, built with
`--features dev`:

1. `RuntimeRunFlagsPlugin` stores the command line in `RuntimeFlags`
2. `ClientDevPlugin` sees `--dev`, allows directory reads in `RuntimePackConfig`, and
   triggers `LoadPackFileEvent` with the path
3. `RuntimePackReaderPlugin`'s observer calls `PackReader::read_pack`
   - a directory: parses and validates `manifest.toml`, then puts the shared and
     `[client.*]` entries in `PackRegistry`
   - a file: checks it is at least 24 bytes, then stops (F1)
4. game code calls `PackAssets::load::<T>(&"self:cube".parse()?)`, which looks the handle up
   in the registry and loads `pack://meshes/mesh.obj`. The `pack://` reader only serves
   files the loaded side declares, so a client can't read server files even in dev

What reading a `.tbpk` should do (from the [tbpk docs](formats/tbpk/v1.md#reading-a-pack)):

1. read and check the header, table of contents, manifest and signature
2. check the license if the realm is `Licensed` (F3)
3. check the index hash and decode the index
4. add the pack to `PackRegistry`, then load assets the same way as from a dev directory.
   Each chunk is hash checked before it is decompressed

## Scripts

`runtime_sandbox` runs each script in its own wasmtime store. Scripts are untrusted:
every byte read back from guest memory is validated, and a bad record is logged and
skipped, never a panic. The ABI lives in `terobit_v1_abi`, the Rust SDK in `terobit_v1`.

1. load: instantiate, fill the handle pool, run `main`, apply its commands
2. every frame: write `FrameInfo`, then call pre-physics, post-physics, pre-render and
   post-render. Before each stage the pool is topped up; after it the command buffer is
   applied
3. a script that traps is poisoned and never called again

### Entity handles

A script refers to its own entities with a `Handle { slot: u32, generation: u32 }`. Slots
index that script's table only, so a script never sees Bevy `Entity` bits or another
script's entities.

- the host reserves slots into a pool the script exports (`_terobit_v1_handle_pool_ptr`,
  a `u32` count plus 256 handles) and refills it before `main`, before every stage, and
  after every command apply, flushes included
- `EntityBuilder::spawn()` pops a handle and writes it at the front of the `SPAWN` record,
  so the script gets its handle back immediately with no host call. If the pool is empty
  it returns an error; `Commands::flush()` refills it
- the host binds a slot only if the script took it from the pool, it isn't bound yet, and
  the generation matches. Freeing a slot bumps its generation, so stale handles never
  resolve; a slot whose generation hits `u32::MAX` is retired instead of wrapping
- a script holds at most `MAX_SCRIPT_HANDLES` (65,536) live slots
- a poisoned script's table is dropped, but its entities stay in the world for now

- `Entity::despawn()` writes a `DESPAWN` record whose payload is exactly the handle. The
  host frees the slot (bumping its generation, so the handle goes stale) and despawns the
  bound entity. It rejects a payload that isn't 8 bytes, or a handle that is unknown, not
  bound, or on the wrong generation, so a double despawn is rejected. If the entity is
  already gone from the world the slot is still freed. Records apply in order, so a
  `SPAWN` and `DESPAWN` of the same handle in one buffer spawn then despawn it, whether
  the buffer is applied at the end of a stage or by `Commands::flush()`

- `Entity::insert(component)` writes an `INSERT` record: the handle, then component
  records in `SPAWN`'s format. A component the entity already has is replaced.
  `Entity::remove::<C>()` writes a `REMOVE` record: the handle, then `u32` component ids,
  for one component or a tuple. Both reject a payload too short for a handle, or a handle
  that is unknown, not bound, or on the wrong generation, and neither changes the slot.
  A `REMOVE` whose ids aren't a whole number of `u32`s removes nothing. Unknown component
  ids are skipped, and components the entity doesn't have are ignored. If the entity is
  already gone from the world, nothing happens and it is logged at debug

Queries will use the same handles.

### Components

Each component is a `#[repr(C)]` `Pod` struct in `terobit_v1_abi::ecs::components` with a
`u32` id. The SDK mirrors it, and the host decodes it in `decode_components.rs`. A
component with the wrong size, non-finite values or out of range values is skipped with a
warning; the rest of the record still applies.

| id | component          | becomes in Bevy                                                  |
|----|--------------------|------------------------------------------------------------------|
| 1  | `Transform`        | `Transform`                                                      |
| 2  | `Mesh`             | a cuboid, sphere or plane `Mesh3d`                               |
| 3  | `Color`            | the mesh's `StandardMaterial`, sRGB. A mesh without one is white |
| 4  | `Camera`           | `Camera3d` with a perspective `Projection`                       |
| 5  | `DirectionalLight` | `DirectionalLight`                                               |

Decoding a mesh or color only inserts `ScriptMesh` or `ScriptColor`, so it works without
the render plugins. `render::apply_script_render` runs in `PostUpdate` and gives them their
`Mesh3d` and material. Equal shapes and equal colors share one asset, up to
`MAX_CACHED_SCRIPT_RENDER_ASSETS` (1,024) of each; past that, each gets its own asset,
freed with its entities, so a script can't grow the cache without bound.

There is no default camera or light: a script that wants to see anything spawns its own.
`tests/examples/source_to_tbpk/hello_cubes1` does.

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
- **Host-owned script handles.** The host picks every slot, so a script can't name a slot
  it wasn't given, and `spawn()` still returns a handle without calling the host.
  Generations make stale handles fail instead of hitting a newer entity.
