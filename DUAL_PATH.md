# Running both data paths (B2 and D2) behind one SDK

This explains how to add the zero-copy builtin path (D2) next to the
staged path (B2) that `experiments/ugc-sdk` and `experiments/ugc-host`
already implement, without changing what script authors write. It started
as a design and an effort estimate. **D2 is now built on branch
`research/d2-zero-copy`** (RESULTS.md, Phase 6): it works and is contained,
but measured through the SDK it runs at 9–30× native against B2's
1.2–4.7×. Section 5 has both the harness numbers this design was based on
and the measured ones. Where the build differs from the design, a "Built:"
note says how.

## What changes for whom

| | Script author | SDK (guest) | Host |
|---|---|---|---|
| B2 (built) | writes `#[system] fn ...(q: Query<...>)` | queries read guest buffers the host filled | stages rows in, runs, copies dirty rows out |
| D2 (built on `research/d2-zero-copy`) | **the same source** | queries call `ugc:ecs/data` imports that the trusted builtin satisfies | points the builtin at Bevy's table columns, runs, sets change ticks for dirty rows |

Authors pick nothing. A script is built twice from the same crate, once
per backend, and the host loads whichever artifact suits it. In practice
the host could even try D2 first and fall back to B2.

## 1. The one API rule to adopt now

D2 can't hand out a `&T` into host memory: the data lives in Bevy's
tables, outside the guest's linear memory. Every query item therefore has
to be a guard that `Deref`s to a value, never a plain reference.

- `&T` in a query yields `Ref<'_, T>` (B2: a wrapped pointer; D2: a local
  copy loaded on fetch).
- `&mut T` yields `Mut<'_, T>` (already the case). B2 writes into the
  staged row and sets a dirty byte. D2 loads a local copy and, on `Drop`,
  writes back only the 4-byte words that changed, setting the row's dirty
  byte as a side effect of the builtin's `set-f32`.

Code that only reads fields through the item (`t.translation.x`, `v.0 *
dt`) compiles unchanged either way. Code that stores a `&T` past the
loop body does not compile on either path, and that is intended. The
current SDK still returns `&T` for read terms; switch it to `Ref<T>`
before authors write real scripts. That's a one-line change per impl,
and it's the only change that touches author code.

## 2. Guest side: one crate, two backends

`ugc-sdk` gets a cargo feature, `backend-direct`, with `backend-staged`
as the default. Everything above the `QueryData::fetch` layer is shared:
the `#[system]` macro, metadata, `Res<Time>`, `Commands`, messages,
`Local`, `State`, and `EntityMap`.

| Piece | Staged (B2, today) | Direct (D2) |
|---|---|---|
| Module kind | core module, **no imports** | component importing `ugc:ecs/data` (the builtin) |
| `QueryData::fetch` | pointer into the staged column + dirty byte | `(col, row)` handle; `Ref`/`Mut` load fields through `get-f32`/`get-u32` |
| `Mut<T>` write-back | in place + dirty byte | on `Drop`, `set-f32` per changed word (the builtin sets the dirty byte) |
| `Query::get(entity)` | guest hash map over the staged entity column | same map, over an entity column the host stages (entities aren't in Bevy table columns contiguously with data) |
| Commands, messages | byte stream in guest memory, read via `ugc_out` | same stream; read via a component export `ugc-out: func() -> list<u8>` |
| Metadata | `ugc_meta_<sys>() -> u64` (ptr, len) | `ugc-meta-<sys>: func() -> string` (component exports must be kebab-case) |

The field mapping is the key D2 detail. The builtin addresses `(col, row,
field)`, where `field` is a 4-byte word index into the component, and the
host supplies `offs[field]` per column. That's how the guest's 40-byte
`Transform` mirror maps onto Bevy's `Transform`, whose `Quat` is 16-byte
aligned. The derive macro already knows each component's size, so under
`backend-direct` it also emits a word count (`size / 4`). The guest-side
`Ref<T>` loads `T` word by word into a local `MaybeUninit<T>`.

Components wider than 16 words don't fit the builtin's four field
offsets. The builtin has to grow per-column offset tables (`FIELDS` is a
compile-time constant there, 4 today), or such components stay on the
staged path (see section 4).

Building: `cargo build --target wasm32-unknown-unknown` for staged, and
`cargo build --features ugc-sdk/backend-direct` followed by
`wasm-tools component new` (or `wit-component` from a build tool) for
direct. One `cargo ugc build` wrapper should produce both artifacts.

Built (`ugc-sdk/src/direct.rs`):
- The guest stays a **core module**, and the host wraps it into a
  component at load time (`ugc-host/src/direct.rs`, `componentize`). A
  separate build step isn't needed: the host generates the WIT world from
  the module's `ugc-meta-*` exports.
- Imports are `rows`, `info`, `get-u32`, `get-row` and `set-u32`, all on
  u32 words; floats travel as bits.
- `get-row` returns all 16 words of a row in one call. The SDK uses it for
  components of 6 or more words.
- The field table is 16 words (64 bytes).
- Entities are read from Bevy's table entity column (stride 8). The
  directory `info` lists, per query, one slot per (table, column), with
  the entity column first.
- Exports are `ugc-meta-<sys>() -> u32` (pointer to `[ptr, len]`) and
  `ugc-run-<sys>(elapsed, dt, frame)`; globals are passed as arguments.

## 3. Host side: one plugin, two runners

Everything up to "build the Bevy system" is shared and already written:

- metadata parsing (`meta.rs`, fuzzed)
- component resolution and the registry
- the access/conflict check
- `QueryParamBuilder` construction
- message channels
- command parsing and application (`cmds.rs` and `ApplyCtx`, fuzzed)
- `ScriptStatus`
- epoch ticker, `StoreLimits`, the trap → disable policy

The difference is `SysCtx::stage_run_apply`. Split it behind a trait:

```rust
trait Runner: Send + Sync {
    /// Called once per system run, between the shared prologue (globals,
    /// change ticks) and the shared epilogue (commands, status).
    fn run(&mut self, qs: &mut [Query<FilteredEntityMut>], ticks: &SystemChangeTick,
           stats: &mut RunStats) -> Result<(), Fail>;
}
struct StagedRunner { /* today's body */ }
struct DirectRunner { store: Store<BuiltinState>, run: component::TypedFunc<(), ()>, .. }
```

`load_script` picks the runner from the bytes: a core module goes to
`StagedRunner`, and a component whose only import is `ugc:ecs/data` goes
to `DirectRunner`, compiled with `CodeBuilder::compile_time_builtins_*`
exactly as `experiments/scripting-bench/src/wasm.rs` does.

Built: an `enum` (`Inst::Staged` / `Inst::Direct`, with `RunFn` to match)
instead of a trait object. The direct body is `SysCtx::direct_run_apply`.

### DirectRunner, per run

1. **Point descriptors at columns.** For each query and each column term,
   fill one `ColDesc` with `ptr`, `len`, `stride`, `rows`, field `offs`,
   and a dirty buffer. The harness did this with Bevy 0.20 contiguous
   queries (`contiguous_iter_mut`, `bypass_change_detection_split`), and
   it is the main integration risk. A script system is built from
   `Query<FilteredEntityMut>`, which has no contiguous access in 0.20.
   Options, in order of preference:
   1. Upstream a `contiguous_iter` for `FilteredEntityMut`. It's a small
      Bevy PR; the table pointers already exist inside it.
   2. In the host, walk `query.iter()` per matched **table** (not per
      entity) and read the column pointer once per table through
      `UnsafeWorldCell::storages()`. One `ColDesc` covers one table, so a
      query that spans several archetypes either runs once per table or
      gets a descriptor array. Per-table runs fit the builtin today, at
      the cost of one guest call per table.
   3. Fall back to staging for that query: this is just B2 for that
      query.
2. **Arm the epoch, call the system.**
3. **After the call:**
   - For each dirty row, set the change tick (`ContiguousComponentTicksMut`
     or `get_mut_by_id` on the row).
   - Run the engine-component validator over dirty rows.

Built: option 2. The host already collects matched tables for B2's
table-direct staging. D2 fills one descriptor per (table, column) and
calls the guest **once** per run. The guest walks the tables through the
directory, so a query spanning several archetypes doesn't need one guest
call per table. The host clears the header after every run, traps
included. Ticks and `fix` run after the call even when it trapped.

### The semantic difference: writes land in place

In B2 nothing reaches the ECS until the host validates it. Those are the
semantics the parity and hostile tests check: rejected writes leave the
old value, and a trap discards the whole run.

In D2 the guest writes straight into the table:

| Situation | B2 | D2 (needed design) |
|---|---|---|
| NaN/Inf write | rejected before landing | the builtin traps on the `set` (validate mode). The run aborts, but **earlier writes in that run are already in the table** |
| Out-of-range but finite value (`translation = 1e30`) | rejected by `UgcEngineComponent::read` | lands, then the post-run validator must **fix up** (clamp, renormalize, or restore) |
| Trap mid-run | nothing lands | partial writes are in the table. The host must still set change ticks for every dirty row (the dirty bytes are host memory, so they survive the trap) and run the fix-up validator |
| Rollback | free | needs a pre-run copy of the writable columns, which is the staging cost D2 exists to avoid |

So D2 needs two things B2 doesn't:

- `UgcEngineComponent` grows a `fn fix(&mut self) -> bool` (repair in
  place; return false if it can't). Engine teams must accept "repair",
  not "reject", for components scripts write directly.
- Any engine component whose invariants can't be repaired cheaply
  (relationships, handles, anything with hooks) must not be written
  through D2.

Built as described: `UgcEngineComponent::fix(&mut self, cfg) -> bool`.
For `Transform` it clamps translation and scale and renormalizes the
rotation, or sets it to identity if it is degenerate. Repairs count as
`rejected_writes`. `tests/direct.rs` checks the trap and repair rows of the
table above.

## 4. Per-column hybrid (recommended shape)

The per-query choice can go one level finer. In one query, columns that
are safe to write in place go direct; columns that need reject-before-land
semantics go staged:

- direct: script components (plain bytes, no invariants), and engine
  components with only "finite float" invariants
- staged: `Transform` (bounds and quaternion), anything with hooks or
  relationships, anything wider than the builtin's field table

The metadata already tells the host each column's kind. The host decides
per column and writes a `ColDesc` either at a Bevy column (direct) or at a
host staging buffer (exactly design C2, which the builtin already
supports). The guest SDK does not need to know which: under
`backend-direct` every column goes through the builtin, and the host
chooses what the descriptor points at.

Not built. Given the Phase 6 numbers, it is not worth building now: a
staged column read through the builtin costs the same per-call overhead
as a direct one.

## 5. When each path wins (from RESULTS.md, N = 100k)

| Workload | B2 | D2 | Notes |
|---|---|---|---|
| Dense read/write (W2) | **4.6×** | 16.4× | builtin accesses keep epoch + instance-flag checks after inlining |
| Three components (W5) | **3.9×**, E **2.9×** | 15.5× | |
| Sparse 1 % writes (W3) | 7.0× | **6.4×** | staging cost dominates B2 |
| Spawn/despawn (W6) | 1.8× | **1.5×** | |
| Staging memory at 100k | ~2.5 MiB guest linear | **~0** | |
| 1000 tiny scripts (W7) | **0.5 ms** | 1.1 ms | component calls ~10× core calls |

**Measured through the SDK** (Phase 6, N = 100k, × native, two runs):

| Workload | B2 (delta staging) | D2 as built |
|---|---|---|
| W1 read-only | **1.2–1.8×** | 8.8–9.0× |
| Dense read/write (W2) | **3.0–3.1×** | 24–25× |
| Three components (W5) | **3.2–3.7×**, E **2.9–4.7×** | 23–28× |
| Sparse 1 % writes (W3) | **1.6–2.8×** | 24–30× |
| Load (4 systems) | **28 ms** | 88 ms |

Two things changed since the table above was drawn. Delta staging made B2's
sparse case cheap, and the SDK's `Ref`/`Mut` copy whole components. The
harness's D read single fields, but the SDK reads every word of the
component (or one `get-row` call for components of 6+ words). So D2 loses
everywhere except staging memory.

Original policy (kept for the record): B2 by default; D2 (hybrid) only for a script whose
queries are large and write sparsely, or where guest memory is the
binding constraint. Revisit D2 for dense loops if Wasmtime stops emitting
epoch checks for inlined, loop-free builtin callees (raise upstream).
**Revised:** B2 only. Revisit D2 only if that upstream change lands, and
measure the sparse case again then.

## 6. Safety: what D2 adds to the trusted base

| | B2 | D2 |
|---|---|---|
| Host reads/writes of guest memory | bounds-checked slices; no Rust references into guest memory | same, for commands and metadata |
| Guest access to host memory | none | through the builtin's checked intrinsics, bounded by each `ColDesc` (`ptr`, `len`, `wlen`) |
| New trusted code | none | the builtin WAT (`ugc-builtin`), `ColDesc::set` invariants, Wasmtime's compile-time builtins and unsafe intrinsics (a new, less-exercised feature) |
| Re-entrancy | impossible (no imports) | the builtin never calls the host, so still none |
| Evidence so far | 20 hostile tests, ABI fuzz with random guests | `ugc-builtin/tests/fuzz.rs`: 60k random calls across plain, validating and fixed-layout builtins, canary-guarded buffers, no out-of-bounds access |

Two more checks are required before shipping D2:

- Descriptor lifetime. A `ColDesc` must never outlive the borrow of the
  column it points at. Fill the descriptors inside the system, clear
  `Header` before returning (including on trap), and keep the `Store`
  behind the system's own `Mutex` so no other code can call into the
  guest while a descriptor is live. The harness's `call_all` already
  clears on every path; make it a drop guard.
- Structural changes during a run. They can't happen: script systems take
  `Query`, not `&mut World`, and commands apply at the next sync point.
  Keep it that way. Any future exclusive-world script API must use B2.

## 7. Testing both paths

Built: set `UGC_TEST_BACKEND=direct` to run `parity.rs`, `delta.rs` and
`hostile.rs` against the D2 build (`experiments/build-guests.sh` builds
both). Tests that use features D2 refuses check for the load error
instead. The D2-only cases below are in `ugc-host/tests/direct.rs`, as
raw WAT guests. The live-column fuzzer is not built.

- **Differential parity.** Build `demo-script` twice and run every test in
  `ugc-host/tests/parity.rs` against both artifacts. B2 and D2 must give
  bit-identical results to native and to each other. The only accepted
  difference is the trap case above.
- **Hostile suite.** Run `hostile.rs` against both. Add D2-only cases:
  `get`/`set` with out-of-range `row`, `field` and `col` (the builtin
  masks `col`/`field` and bounds-checks against `len`, so it traps), and
  a trap after partial writes (change ticks set, fix-up applied).
- **Fuzz.** Extend the builtin fuzzer (already canary-guarded) to
  descriptors pointing at real Bevy columns while the world is mutated
  between runs.

## 8. Effort

| Work | Estimate |
|---|---|
| SDK: `Ref<T>`, `backend-direct` fetch/`Mut` drop path, component exports, build wrapper | 3–4 days |
| Host: `Runner` split, `DirectRunner`, per-table descriptors via `UnsafeWorldCell` (or the upstream contiguous API), change ticks, fix-up validators | 5–8 days |
| Per-column hybrid | 2–3 days |
| Differential tests, D2 hostile cases, fuzz with live columns | 3–4 days |
| **Total** | **~3 weeks** for one engineer, on top of the B2 work in INTEGRATION.md |

Recommendation: ship B2 + E first. Make the `Ref<T>` API change now so
script source never has to change. Add D2 only when a real script shows a
large, sparse-write query that B2's staging can't keep up with.
