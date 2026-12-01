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
release build can't read a dev directory. The same goes for `--physics-debug`, which draws
every collider as a wireframe.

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
| `runtime_core`      | every Bevy plugin group the runtime uses: `RuntimeCorePlugins` (task pools, time, transforms, states, the asset server, run flags, the pack reader, the sandbox and physics; add it first) plus window, render, ui, input, scene, animation, audio and picking, one module each |
| `runtime_assets`    | everything about packs: format types, `manifest.toml` loading, the pack writer, the pack reader and the asset registry. See its [README](../crates/runtime/runtime_assets/README.md) |
| `runtime_consts`    | dependency free, `no_std` constants: pack format limits and versions, integrity contexts, wasm fuel, physics limits and defaults, and the runtime tools' log names and paths |
| `runtime_run_flags` | turns `--flag value value --other` into the `RuntimeFlags` resource         |
| `runtime_logging`   | terminal and daily log file output, plus a panic hook that logs panics       |
| `runtime_sandbox`   | runs wasm modules: loading, update stages, the command buffer and per-module entity handles. See [Modules](#modules) (F6) |
| `runtime_physics`   | physics with `rapier3d`: `PhysicsBody` and `PhysicsCollider` synced into rapier and stepped at the realm's fixed rate in `FixedUpdate`, poses written back to `Transform`s. No render dependencies. See [PHYSICS](PHYSICS.md) (F12) |
| `client_consts`     | dependency free, `no_std` client constants: run flag names, the client's log names, binary name and output folder |
| `client_dev`        | the client's `--pack-file` handling in both modes, and `--dev` and `--physics-debug` (collider wireframes with gizmos, F9 toggles them), which are compiled only with its `dev` feature (which also turns on `runtime_assets/dev`, the only way to trust the dev root, and pulls in `runtime_physics` and Bevy's gizmos) |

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
- `RuntimeStageOrderPlugin` in core orders the sandbox's `SandboxSystems::PrePhysics`
  before physics' `SyncIn` and `PostPhysics` after `SyncOut`, so neither crate depends on
  the other. Set ordering doesn't depend on plugin order
- `PhysicsPlugin` is last in core: it reads the realm's settings from the `PackRegistry`
  the pack reader adds, and on each `PackReadEvent`, and sets `Time<Fixed>` and the
  `Time<Virtual>` tick cap, which `TimePlugin` adds. Its sync and step run in
  `FixedUpdate`, see [PHYSICS](PHYSICS.md#the-fixed-tick)
- core adds `PhysicsPlugin` without interpolation, which is what the server will want. The
  client replaces it with `RuntimeCorePlugins.set(PhysicsPlugin { interpolate: true })`, so
  rendered bodies move smoothly between ticks. Interpolation runs in `PostUpdate` before
  transform propagation, see [PHYSICS](PHYSICS.md#interpolation)

## Building a pack

This part works. `PackWriter` in `runtime_assets::pack::writers` does it, and
`cargo xtask pkgen` drives it.

1. `load_manifest` parses `manifest.toml` and checks ids, handles, the `[physics]`
   settings and every path against the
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

`runtime_sandbox` runs each module in its own wasmtime store. Modules are untrusted:
every byte read back from guest memory is validated, and a bad command buffer is rejected
whole and reported back, never a panic. The ABI lives in `terobit_v1_abi`, the Rust SDK in
`terobit_v1`.

1. load: instantiate, fill the handle pool, run `main`, write back its mirrors, apply its
   commands
2. every frame: post-render for the frame before (in `First`), then write `FrameInfo`'s
   frame fields, then pre-physics and post-physics once per physics tick (0 to 4 times,
   in `FixedUpdate` around the physics step, see
   [PHYSICS](PHYSICS.md#the-fixed-tick)), then pre-render (in `Update`). The tick fields
   are written again before each physics stage call. Right before post-physics the
   tick's contact events are queued for the modules they are about. Before each stage
   call the host frees slots of entities that were removed, writes the next batch of
   despawn notices and of contact notices and tops up the pool, so a frame of four ticks does this ten times and a notice is
   still delivered once. During the call the module may read and write its entities'
   components through DIRECT queries and its MIRROR copies. Mirrors are synced before
   the call and written back after it, then the command buffer is applied and its status
   written
3. a module that traps is poisoned and never called again, not even in the rest of the
   frame's ticks

Every call into a module (each stage call, each frame info write, instantiation) gets a
fresh `WASM_CYCLE_BUDGET` deadline, a trap guard per call rather than a frame budget.

### FrameInfo

The host writes a 48 byte `FrameInfo` (`terobit_v1_abi::frame_info`) at the address the
module exports. The frame fields are written once per frame before the fixed loop, so
the first tick already sees them; the tick fields before every physics stage call.
Post-render sees the frame it finishes.

| offset | field               | type  | kind  | meaning                                       |
|--------|---------------------|-------|-------|-----------------------------------------------|
| 0      | `delta_secs`        | `f64` | frame | game time since the previous frame; for render stages |
| 8      | `elapsed_secs`      | `f64` | frame | game time since the module was loaded         |
| 16     | `frame`             | `u64` | frame | frames since the module was loaded, from 0    |
| 24     | `tick`              | `u64` | tick  | in the physics stages the tick being run (from 1); in the render stages the last completed one |
| 32     | `fixed_delta_secs`  | `f64` | tick  | one tick's length, `1 / tick_rate`; what the physics stages advance by |
| 40     | `ticks_this_frame`  | `u32` | frame | ticks this frame runs, worked out before the first one |
| 44     | `overstep_fraction` | `f32` | frame | where between the last tick and the next the frame is drawn; for render stages |

The tick fields come from `Time<Fixed>`, so they are right with or without the physics
plugin.

### Entity handles

A module refers to its own entities with a `Handle { slot: u32, generation: u32 }`. Slots
index that module's table only, so a module never sees Bevy `Entity` bits. It sees other
modules' and the host's entities only through read-only handles from physics queries
(below).

- the host reserves slots into a pool the module exports (`_terobit_v1_handle_pool_ptr`,
  a `u32` count plus 256 handles) and refills it before `main`, before every stage, and
  after every command apply, flushes included
- `EntityBuilder::spawn()` pops a handle and writes it at the front of the `SPAWN` record,
  so the module gets its handle back immediately with no host call. If the pool is empty
  it returns an error; `Commands::flush()` refills it
- the host binds a slot only if the module took it from the pool, it isn't bound yet, and
  the generation matches. Freeing a slot bumps its generation, so stale handles never
  resolve; a slot whose generation hits `u32::MAX` is retired instead of wrapping
- a module holds at most `MAX_MODULE_HANDLES` (65,536) live slots
- a poisoned module's table is dropped, but its entities stay in the world for now
- every spawned entity gets a `ModuleOwned { module, handle }` marker

- `Entity::despawn()` writes a `DESPAWN` record whose payload is exactly the handle. The
  host frees the slot (bumping its generation, so the handle goes stale) and despawns the
  bound entity. If the entity is already gone from the world the slot is still freed
- `Entity::insert(component)` writes an `INSERT` record: the handle, then component
  records in `SPAWN`'s format. A component the entity already has is replaced
- `Entity::remove::<C>()` writes a `REMOVE` record: the handle, then `u32` component ids,
  for one component or a tuple. Components the entity doesn't have are ignored

Query rows name their entities with the same handles.

Read-only handles: a physics query hit on an entity the module doesn't own gets a slot in
the module's table in a `Foreign(entity)` state, one per entity, found again through a
per-table map, so the same entity always has the same handle
([PHYSICS](PHYSICS.md#read-only-handles)).

- `handle_get(slot, generation, component, out, len)` reads one component of any entity
  the module has a handle to, owned or read-only, and returns its size, or 0 if the
  entity doesn't have it
- `SPAWN`, `DESPAWN`, `INSERT` and `REMOVE` through one reject the buffer with
  `READ_ONLY_HANDLE`. DIRECT and MIRROR rows are only the module's own entities
- the entity gets a `ForeignHeld` marker listing its holders. Despawning it removes the
  marker, whose observer logs each holder's handle in `ModuleDespawnLog`, so holders get
  one despawn notice each and their slots are freed, the same path as their own entities
- `handle_release(slot, generation)` frees one with no notice
- they count against `MAX_MODULE_HANDLES`, and at most `MAX_MODULE_FOREIGN_HANDLES`
  (8,192) are held; past either a hit comes back with `NULL_HANDLE` and
  `HIT_HANDLE_REFUSED`
- `NULL_HANDLE` is all bits set; no slot ever reaches `u32::MAX`

### Command buffers

Each buffer is all or nothing, and behaves the same at the end of a stage, after `main`,
and through `flush_commands`. `commands::apply_buffer` does it in two passes:

1. plan: `commands::plan::Planner` decodes and checks every record in order, without
   touching the world or the handle table. It tracks each handle it touches in an overlay,
   so a `SPAWN` then a `DESPAWN` of the same handle checks out, and anything after that
   `DESPAWN` sees a stale handle. Components are decoded into plain values here
2. apply: only if every record checked out, the steps run in order on the world

A record fails if its opcode is unknown, its payload is the wrong length, its handle is
unknown, stale, or in the wrong state, its entity is gone, or any component is malformed,
out of range or unknown. A buffer whose records don't fit (a header or length that runs
past the end) or that lies outside guest memory fails as a whole. On failure nothing is
applied, every handle a `SPAWN` in the buffer named is freed so it neither leaks nor
comes back from the pool with the same generation, and the failing record is reported.
The guest's buffer is cleared either way.

### Command status

After every buffer it reads the host writes a 12 byte `CommandStatus` to the address the
module exports as `_terobit_v1_command_status_ptr`:

| bytes      | field                                                         |
|------------|---------------------------------------------------------------|
| `u32` (LE) | `code`, 0 for ok or a rejection reason below                  |
| `u32` (LE) | `record`, index of the failing record, `u32::MAX` if none     |
| `u32` (LE) | `opcode`, opcode of the failing record, 0 if none             |

| code | name                 | meaning                                                         |
|------|----------------------|-----------------------------------------------------------------|
| 0    | `OK`                 | every record was applied                                        |
| 1    | `MALFORMED_BUFFER`   | a record doesn't fit, or the buffer is outside guest memory     |
| 2    | `UNKNOWN_OPCODE`     | the opcode isn't one this host knows                            |
| 3    | `BAD_PAYLOAD`        | too short for a handle, a `DESPAWN` that isn't 8 bytes, a torn `REMOVE` id list |
| 4    | `UNKNOWN_HANDLE`     | the slot was never handed out                                   |
| 5    | `STALE_HANDLE`       | the generation doesn't match: the entity is gone                |
| 6    | `WRONG_HANDLE_STATE` | a `SPAWN` of a handle not taken from the pool, or another command on an unbound handle |
| 7    | `ENTITY_GONE`        | the handle was bound but its entity no longer exists            |
| 8    | `BAD_COMPONENT`      | a component is malformed, the wrong size, or out of range       |
| 9    | `UNKNOWN_COMPONENT`  | a component id isn't one this host knows                        |
| 10   | `LIMIT_REACHED`      | the module would own more rigid bodies or colliders than its caps, counted record by record |
| 11   | `READ_ONLY_HANDLE`   | a record names a read-only handle from a physics query          |

`flush_commands` now returns the code as an `i32` too, so the SDK's `Commands::flush()`
returns a `Result`. `Commands::last_status()` reads the struct. Changing the import's
signature means modules built against the old SDK no longer link and need a rebuild.

### Despawn notices

When something other than a module's own `DESPAWN` removes one of its entities (host code,
a parent's despawn, a scene unload, or removing the `ModuleOwned` marker), the module is
told. An observer on removal of `ModuleOwned` logs `(module, handle, entity)` in the
`ModuleDespawnLog` resource, so nothing scans the world per frame. Before each stage, and
before and after each buffer is applied, the host drains that module's entries: a handle
still bound to the logged entity has its slot freed and is queued as a notice. A module's
own `DESPAWN` frees the slot before despawning, so its entry no longer matches and makes no
notice. Entries for poisoned modules are dropped.

Before each stage the host writes the next batch to the address the module exports as
`_terobit_v1_despawn_notices_ptr`, replacing the last stage's:

| bytes                 | field                                           |
|-----------------------|-------------------------------------------------|
| `u32` (LE)            | `count`, at most 64                             |
| `u32` (LE)            | `overflow`, 1 if more stay queued, else 0       |
| `[Handle; 64]`        | `handles`, only `..count` are valid             |

520 bytes, kept apart from `FrameInfo`, which is 48. Notices past 64 wait for the next
stages. A module without the export gets none, and its queue is dropped. The SDK's
`despawned()` returns them as `Entity` values, which are already stale.

As a fallback, a command that names a bound handle whose entity is gone frees the slot
and queues a notice too, instead of leaking it.

### Contact notices

When a collider with `report_events` starts or stops touching another one, the module
that owns its entity is told (`contacts.rs` in the sandbox, `ContactNotices` in
`terobit_v1_abi::notices`, [PHYSICS](PHYSICS.md#contact-notices)). Physics buffers each
tick's events in `PhysicsWorld`; right before the post-physics stage, `route_contacts`
queues each one for the modules that own one of its two entities with a collider that
reports, as `this`, with `other` the module's own handle, a read-only handle (the
query's, under the same cap) or null. An observer on removing `PhysicsCollider` keeps
who owned a removed collider in `ContactRouting`, since its stop comes in the next step,
after `ModuleOwned` is gone. Each module's queue holds at most
`MAX_MODULE_CONTACT_NOTICES` (4,096); past that new events are counted as dropped.

Before each stage the host writes the next batch to `_terobit_v1_contact_notices_ptr`,
replacing the last stage's:

| bytes                   | field                                                |
|-------------------------|------------------------------------------------------|
| `u32` (LE)              | `count`, at most 128                                 |
| `u32` (LE)              | `overflow`, 1 if more stay queued, else 0            |
| `u32` (LE)              | `dropped`, events lost to the queue cap since the last write |
| `[ContactEvent; 128]`   | `events`, 48 bytes each, only `..count` are valid    |

6,156 bytes. As with despawn notices, a module without the export gets none (and no
read-only handles are handed out for it), one whose buffer doesn't fit in its memory or
whose export traps keeps them queued, and the host never reads the buffer back. The
SDK's `physics::contacts()` returns them as typed `ContactEvent`s.

### Queries (DIRECT mode)

Commands create, destroy and replace components a buffer at a time. To read components,
or change many every frame, a module uses a query: host calls that copy one component of
one entity in or out, in the same byte layout `SPAWN` uses. `direct.rs` holds the host
side, `terobit_v1_abi::ecs::direct` and `crosspoints::query` the ABI.

1. register: `query_register(terms_ptr, terms_len)` takes a list of 8 byte terms,
   `{ access: u32, component: u32 }` with access 0 With, 1 Read or 2 Write, and returns a
   query id. The host rejects unknown access values or component ids, a component named
   twice, and Read plus Write of one component. The same list returns the same id, and a
   module may register at most 256 distinct queries
2. bind: `view_bind(query)` lists the matching rows now and returns how many there are.
   The view's id is the query id. Binding again replaces the view
3. access: `row_handle`, `get`, `set`, `get_range` and `set_range`. `get` needs Read or
   Write of the component, `set` needs Write. A range covers at most 1,024 rows and is all
   or nothing

Every call returns an `i32`: an id or a row count, `0` for success, or a negative
`DIRECT_*` code (out of bounds, bad length, stale view, row out of range, not writable,
bad component, row gone, ...). Nothing is written to guest memory on an error, and no
argument can make the host panic or trap; only a guest with no exported `memory` traps.

- only entities in the module's own handle table, still carrying its `ModuleOwned`
  marker, are rows. Host entities and other modules' entities are invisible. Rows are in
  slot order, so they're stable within a stage
- `view_bind` (and a mirror's full resync, which shares `direct::matching_rows`) is one
  pass of a Bevy query built at runtime over the archetypes with the marker and every
  term's components, then a pass over the handle table in slot order. A camera term also
  checks the projection is perspective
- a view lasts one stage. The host clears every view when a stage or `main` returns and
  whenever a command buffer is applied, flushes included, since the world may have
  changed. A cleared view returns `STALE_VIEW`. The SDK also tracks binds itself, so an
  old `Query` value goes stale once the same query is bound again
- each access checks the row again: if its entity, or the component, is gone since the
  bind, the call returns `ROW_GONE` and touches nothing
- `set` decodes with `decode_component`, the same checks as `SPAWN`, then writes through
  Bevy's `Mut`, so change detection (and `apply_module_render` for meshes and colors)
  sees it. `get` encodes what the host holds, so a rotation comes back normalized and a
  mesh's unused sizes come back as 0
- in the SDK, `Query::<F>::query()` registers `F` on first use (cached per type) and
  binds it. It has `len()`, `rows()`, `entity(row)`, typed `get::<C>(row)` and
  `set::<C>(row, &c)`, and `get_range`, `set_range` and `get_all`, which split long runs
  into 1,024 row calls

`.direct()` picks DIRECT; MIRROR is picked with `Mirror::<F>::open()` (or `.mirror()` on
a bound `Query`).

#### Why there are no inlined builtins

Reading and writing Bevy's component memory from wasm without a host call was looked
at and dropped. In wasmtime 50 and 51, compile-time builtins and the unsafe intrinsics
they need (native loads and stores) only exist for components, and a component instance
exposes no core memory to the host. Every module would have to become a component, and
then the host could no longer read or write guest memory directly: the command buffer,
handle pool, notices, status, frame info and MIRROR's in-place columns would all break,
and host imports would copy data through the canonical ABI. Of Bevy's components, only
`Transform` and the module color have layouts a builtin could write soundly; the mesh,
camera and light are Rust enums or hold them. DIRECT host calls were made faster
instead, and MIRROR stays the fast path for bulk reads and writes.

### Queries (MIRROR mode)

A mirror keeps a copy of a query's rows in the module's own memory, so reading and
writing them costs no host calls. `mirror.rs` holds the host side,
`terobit_v1_abi::ecs::mirror` and `crosspoints::mirror` the ABI. It is a DIRECT query
registered with `query_register` first, so the terms, ids, checks and visibility are the
same, and one query can be used in both modes.

The module lays out a header and calls `mirror_register(query, header_ptr)`, which syncs
it right away. The header is 52 bytes, then 8 bytes per term:

| offset | field            | by    |   | offset | field            | by   |
|--------|------------------|-------|---|--------|------------------|------|
| 0      | `capacity`       | guest |   | 28     | `added`          | host |
| 4      | `handles_ptr`    | guest |   | 32     | `removed`        | host |
| 8      | `term_count`     | guest |   | 36     | `writeback_code` | host |
| 12     | `busy`           | guest |   | 40     | `written`        | host |
| 16     | `len`            | host  |   | 44     | `rejected`       | host |
| 20     | `sync_code`      | host  |   | 48     | `first_bad_row`  | host |
| 24     | `flags`          | host  |   | 52     | per term: `data_ptr`, `dirty_ptr` | guest |

Columns hold `capacity` rows: 8 byte handles, components in the DIRECT layout, and for
Write terms a dirty bitset of `ceil(capacity / 64)` `u64` words. When it needs more rows,
the host calls the module's `_terobit_v1_mirror_reserve(query, rows)` export, which
grows the columns and rewrites the header.

The module can change any byte of its mirror at any time, so the header is read again
and checked before every sync and every writeback: in bounds, `term_count` matching,
every column and bitset in bounds at full capacity, nothing overlapping anything else or
the header. Nothing from an earlier read is reused, and the host only ever trusts its own
row list, never the guest's handle column. A bad header is reported as `BAD_HEADER` and
nothing else is touched.

- sync, before every stage and after every flush's commands: first structure. Observers
  on adding and removing each queryable component and the `ModuleOwned` marker log the
  module's entities in a per-module journal (`mirror::journal`); a sync re-checks only
  those, appends new matches and swap-removes rows that stopped matching. Rows are not
  stable across syncs; the handle column is the identity. Then data: each column is one
  pass over Bevy's change ticks for module-owned entities with that component, and only
  rows changed since the last sync are copied. The first sync, a moved or resized header,
  and a journal that overflowed (16,384 entries) rewrite every row and set `RESYNCED`
- writeback, after every stage and at the start of every flush, before commands: each
  Write column's bitset is walked a 64 row word at a time; each dirty row is checked
  exactly as DIRECT `set` checks it and written through Bevy's `Mut`, then the bits are
  cleared. Bad rows are skipped and counted (`written`, `rejected`, `first_bad_row`)
- a writeback stamps its writes with a change tick of its own and the next sync skips
  values with that tick, so the module's own writes aren't copied back while DIRECT
  `set`s, host writes and other mirrors' writebacks still are
- Read and With columns, the handle column and host header fields are the host's:
  edits to them are ignored and overwritten the next time that row is copied
- if DIRECT `set` and a writeback write the same component of the same row in one
  stage, the writeback runs after the stage and wins
- a mirror holds at most `MAX_MIRROR_ROWS` (65,536) rows, and a module's mirrors at most
  `MAX_MODULE_MIRROR_BYTES` (64 MiB); past either the sync fails with an error code and
  `len` 0, without calling reserve. A reserve that fails is `RESERVE_FAILED`; one that
  traps poisons the module
- while the reserve export runs, query and mirror calls return `UNAVAILABLE` and the
  world can't be reached
- in the SDK, `Mirror::<F>::open()` registers and lays out the mirror on first use. It has
  `len()`, `handles()`, `read::<C>()` and `get::<C>(row)` for any term, and
  `get_mut::<C>(row)` and `iter_mut::<C>()` for Write terms, which set the dirty bit as
  they hand a row out, so there is no way to change a row without marking it. A live
  `Mirror` sets `busy`: a second one of the same query fails, a flush skips it, and the
  SDK's reserve refuses to move its columns. `status()` and `changes()` read the host's
  fields

### Physics queries

Host calls in the `terobit_v1` import module, next to the DIRECT and MIRROR ones; the
import check only allows that module, so they need nothing more there. `physics_query.rs`
holds the host side, `host/physics.rs` links them, and `terobit_v1_abi::ecs::physics`,
`crosspoints::{physics, handles}` hold the ABI ([PHYSICS](PHYSICS.md#queries)).

| call             | arguments                                     | returns                          |
|------------------|-----------------------------------------------|----------------------------------|
| `raycast`        | request pointer, hits pointer, hits length    | hits written (0 or 1), or `QUERY_*` |
| `raycast_all`    | as `raycast`                                  | hits written, or `QUERY_*`       |
| `shapecast`      | as `raycast`                                  | hits written (0 or 1), or `QUERY_*` |
| `overlap`        | as `raycast`                                  | hits written, or `QUERY_*`       |
| `handle_get`     | slot, generation, component id, out pointer, out length | bytes written, 0 if absent, or `HANDLE_*` |
| `handle_release` | slot, generation                              | 0, or `HANDLE_*`                 |

Every argument is checked and nothing is written unless the call succeeds; no argument
traps. A module call (a stage or `main`) may make `MAX_PHYSICS_QUERIES_PER_STAGE` (1,024)
queries, which together may reach `MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE` (16,384)
colliders: every collider whose bounding box a ray or shape crosses costs one, hit or not
(`QueryBudget`). Past either, calls return `QUERY_LIMIT_REACHED`; both reset in
`with_world`.

### Physics guards

`physics_guard.rs` is the sandbox's half of the hostile-load guards
([PHYSICS](PHYSICS.md#hostile-load)). `on_physics_removed` logs which module owned an
entity physics took out (crowded, not finite or out of bounds); the module sees only its
components gone. `watch` runs first in the post-physics system: it smooths each step's
time and, when it stays over `PHYSICS_TICK_BUDGET_MICROS`, warns, then poisons the module
that owns most of the awake bodies and contact pairs and takes its physics away. The
planner also caps bodies and colliders across all modules together
(`MAX_WORLD_MODULE_BODIES`, `MAX_WORLD_MODULE_COLLIDERS`).

### Components

Each component is a `#[repr(C)]` `Pod` struct in `terobit_v1_abi::ecs::components` with a
`u32` id. The SDK mirrors it, and the host decodes it in `decode_components.rs`. A
component with the wrong size, non-finite values or out of range values, or an unknown id,
rejects the whole buffer it's in.

| id | component          | becomes in Bevy                                                  |
|----|--------------------|------------------------------------------------------------------|
| 1  | `Transform`        | `Transform`                                                      |
| 2  | `Mesh`             | a cuboid, sphere or plane `Mesh3d`                               |
| 3  | `Color`            | the mesh's `StandardMaterial`, sRGB. A mesh without one is white |
| 4  | `Camera`           | `Camera3d` with a perspective `Projection`                       |
| 5  | `DirectionalLight` | `DirectionalLight`                                               |
| 6  | `RigidBody`        | `runtime_physics::PhysicsBody`                                   |
| 7  | `Collider`         | `runtime_physics::PhysicsCollider`                               |
| 8  | `Velocity`         | `runtime_physics::PhysicsVelocity`                               |
| 9  | `ExternalForce`    | `runtime_physics::PhysicsExternalForce`                          |
| 10 | `ExternalImpulse`  | `runtime_physics::PhysicsExternalImpulse`                        |

The physics components are decoded through `runtime_physics`'s own constructors, so host
and module values follow one set of rules; their layouts and rules are in
[PHYSICS](PHYSICS.md#abi-components-step-3). The sandbox depends on `runtime_physics`,
never the other way round. The `Collider`'s `report_events` (step 5) turns on contact notices for it. A buffer
that would give a module more than
`MAX_MODULE_BODIES` bodies or `MAX_MODULE_COLLIDERS` colliders is rejected with
`LIMIT_REACHED`. DIRECT `set` and MIRROR writeback of a physics component only write a
value that differs, so rewriting an unchanged one doesn't wake a body or reapply its
force, and a `Transform` rotation that is already unit length is kept bit for bit, so
writing back an unchanged `Transform` isn't a teleport.

Bevy requires a `Transform` on cameras and lights, so adding a `Camera` or
`DirectionalLight` to an entity without one also gives it an identity `Transform`. The
entity then matches queries on `Transform`, and removing the camera or light leaves it.

Decoding a mesh or color only inserts `ModuleMesh` or `ModuleColor`, so it works without
the render plugins. `render::apply_module_render` runs in `PostUpdate` and gives them their
`Mesh3d` and material. Equal shapes and equal colors share one asset, up to
`MAX_CACHED_MODULE_RENDER_ASSETS` (1,024) of each; past that, each gets its own asset,
freed with its entities, so a module can't grow the cache without bound.

There is no default camera or light: a module that wants to see anything spawns its own.
`tests/examples/source_to_tbpk/hello_cubes1` does, then spins and bobs its cubes each
frame through a `Mirror<(Read<Mesh>, Write<Transform>)>`.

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
- **Host-owned module handles.** The host picks every slot, so a module can't name a slot
  it wasn't given, and `spawn()` still returns a handle without calling the host.
  Generations make stale handles fail instead of hitting a newer entity.
