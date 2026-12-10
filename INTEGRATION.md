# INTEGRATION: moving the B2 + E prototype into the engine

How to take `experiments/ugc-sdk`, `ugc-sdk-macros` and `ugc-host` into
production. Nothing here has been applied: per `PLAN.md` and the parent
commit's `CONVENTIONS.md`, production code is for the team to change. The
target layout is the production tree at commit `2e48c03` (this branch's
HEAD deleted it and keeps only research artifacts).

## Where things stand

| Production (2e48c03) | Prototype (this branch) |
|---|---|
| `crates/runtime/runtime_sandbox`: default `Engine`, one `Store<()>`, empty pack-loaded observer, epoch interruption marked TODO | `ugc-host`: `UgcScriptingPlugin`, epoch ticker thread, per-script `Store` with `StoreLimits`, a real Bevy system per script system, validation, ownership, caps, diagnostics |
| `sdk/terobit_sdk`: placeholder | `ugc-sdk` + `ugc-sdk-macros`: `#[system]`, `Query`/`Ref`/`Mut`/`With`/`Without`/`Changed`, `Res<Time>`, `Commands`, `MessageWriter`/`MessageReader`, `Local`, `State`, `EntityMap` |
| Test modules: `cdylib` core modules exporting ad-hoc functions | `guests/demo-script` (W1–W9 in SDK form), `guests/hostile-sdk` |
| No host API | ABI v1, no host imports at all (see `ugc-sdk/src/lib.rs` header) |

## Steps

Ordered so each step lands working. Estimates are for one engineer who
knows the codebase.

1. **SDK crate (1 day).** Move `ugc-sdk` and `ugc-sdk-macros` to
   `sdk/terobit_sdk` and `sdk/terobit_sdk_macros`, and re-export the
   macros. Keep `ABI_VERSION = 1`. Add a guest `.cargo/config.toml`
   template that sets `-C link-arg=-zstack-size=65536` (a 64 KiB shadow
   stack instead of 1 MiB per instance), `panic = "abort"`, `lto = "fat"`,
   `opt-level = 3`.
2. **Host crate (1–2 days).** Replace `runtime_sandbox`'s stub `Engine` and
   `Store<()>` with `ugc-host`, and add `UgcScriptingPlugin` to the app.
   Keep the engine settings from the prototype: epoch interruption on,
   `max_wasm_stack` capped, `memory64` and threads off. Production
   already depends on `wasmtime = 51.0.1` and `bevy = 0.20.1`, the
   versions everything here was built against. Add `bevy_time` if the
   app doesn't already have `TimePlugin`.
3. **Pack loading (1–2 days).** Have the pack-loaded observer call
   `load_script(world, pack_name, bytes)`. Add a `Module` cache keyed by a
   content hash. The prototype compiles on every load: 27 ms for the 74 KiB
   demo script, against 0.13 ms to load a precompiled `.cwasm` with
   `Module::deserialize` (`experiments/results/phase4_load_cost.md`). The
   whole `load_script` is also ~26 ms, so compiling is nearly all of it.
   Report `load_script` errors to the pack UI: they are specific, for
   example "scripts may not import anything", "engine component
   Transform is 40/4 bytes, script says 12/4", "two queries conflict".
4. **Fast staging (done in the prototype; ~1 day left).** Staging reads and
   writes Bevy's table columns directly (`UgcCells`, on by default via
   `UgcConfig::table_staging`):
   - ids are collected from each matched table's `entities()` slice;
   - `Changed` is evaluated on tick slices;
   - `Transform` is converted and validated in one monomorphized loop per
     table run.

   - delta staging keeps staged rows in the guest between frames and
     copies only rows that changed (`UgcConfig::delta_staging`, default
     on).

   Frames went from 12–28× native to 1.5–4.2×. Before shipping:
   - **Safety review of `UgcCells`.** It declares no access and relies on
     the system's own queries for it. Its soundness argument is in its doc
     comment; have someone who knows Bevy's internals sign it off. If an
     upstream contiguous iterator for `FilteredEntityMut` lands, switch to
     it and delete the unsafe code.
   - The `track_location` (`changed_by`) column isn't updated on
     write-back. Update it if the game enables that feature.
   - Scripts see rows in table-id order. Bevy specifies no order either,
     but document it for authors.
   - Delta staging misses writes made with `bypass_change_detection`
     until the row changes again. Check whether any engine system does
     that to a component scripts read; if so, turn delta staging off or
     mark those writes changed.
5. **Engine components (2–3 days, then ongoing).** For each engine
   component scripts may touch, implement `UgcEngineComponent` (layout,
   `write`, a validating `read`) and register it. Only `Transform` exists
   today. Start with the components the first UGC packs need. Each one is
   part of the safety review: `read` decides what reaches the ECS.
6. **Dense `EntityMap` (done in the prototype).** It's an array indexed
   by entity index with a generation check. W5-E's guest time at 100k fell
   from 1.9 ms to 0.66 ms, and the frame from 7.0× to 4.2× native.
   - Stale entries are invisible and get replaced when Bevy reuses the
     index, so there's no despawn sweep.
   - Add one only if scripts store values that must be dropped promptly,
     such as handles. The host would pass the frame's despawned entities
     through an `ugc_despawned` export, and the SDK would clear them from
     every map.
   - `EntityMap::retain` covers manual pruning today.
   - `ugc_sdk::Entity::index` decodes Bevy's bit-inverted `to_bits`
     layout. `entity_bits_layout_and_reuse_match_sdk` fails if a Bevy
     upgrade changes it.
7. **Lifecycle (2 days).**
   - Unload and hot reload: `remove_systems_in_set(UgcSystemSet(id, _))`,
     then despawn `ScriptOwned(id)` entities, drop the store, and reload.
   - Track `spawned_alive` with an `on_remove` hook on `ScriptOwned`. Today
     the counter only drops when the script despawns its own entities.
8. **Messages across scripts (1–2 days, if wanted).** Channels and script
   components are namespaced per script (`script:<module>:<Name>`). A
   shared namespace, for example `shared:<Name>` declared by a
   game-provided crate, would let packs talk to each other. It needs a
   registry of who may define a shared type.
9. **Diagnostics (1 day).** Surface `ScriptStatus`: disabled reason,
   rejected writes and commands, per-phase timings. Disable a script after
   N rejected writes per second if you'd rather fail closed.
10. **iOS / Pulley (1–2 days).** Under Pulley, cap `max_wasm_stack` at
    64 KiB; the interpreter otherwise allocates 512 KiB per store. The
    prototype's ABI has no host calls, so nothing else changes. Expect
    50–100× native on dense loops.

**Total: about 2–3 weeks** to production quality, including the rest of step 4. Add
~3 weeks for the D2 path if it's ever needed (`DUAL_PATH.md`).

## API breaks (current core modules → SDK ABI v1)

There is no production host API today, so no host-side API breaks. For
guests:

| Before | After |
|---|---|
| Any exports, any imports | **No imports at all.** A module that imports anything is refused at load. |
| Ad-hoc exported functions | Exports are generated by the SDK: `ugc_abi`, `ugc_meta_<sys>`, `ugc_run_<sys>`, `ugc_prepare`, `ugc_prepare_msgs`, `ugc_globals`, `ugc_out`, and `memory`. Authors write `#[system]` functions only. |
| Default 1 MiB stack | 64 KiB (`-zstack-size=65536`). Deep recursion overflows sooner, and traps cleanly (tested). |
| — | Components and messages must be `#[repr(C)]`, `Copy`, with no padding and no `bool`/enums/pointers. The derive enforces this at compile time. |
| — | Query items are guards (`Ref<T>`, `Mut<T>`), not `&T`/`&mut T`, so the same source can run on the D2 path later. |
| — | Spawned entities are owned by the script. Scripts can't despawn, or add/remove engine components on, entities they didn't spawn. They may attach their own script components to any entity. |
| — | Commands and messages apply at the next sync point: readers see a message the frame after it's written. |

All existing test modules have to be rebuilt against the SDK. They're
placeholders, so the cost is nil.

## Ergonomics: SDK script versus native Bevy

The same system, as an author writes it and as the engine would:

```rust
// Script (ugc-sdk)                                // Native Bevy
#[system]
fn w2_integrate(time: Res<Time>,                   fn w2(time: Res<Time>,
                mut q: Query<(&Vel, &mut Transform)>) {      mut q: Query<(&Vel, &mut Transform)>) {
    let dt = time.delta_secs();                        let dt = time.delta_secs();
    for (v, mut t) in q.iter_mut() {                   for (v, mut t) in &mut q {
        t.translation += v.0 * dt;                         t.translation += v.0 * dt;
    }                                                  }
}                                                  }
```

| Feature | Script | Notes |
|---|---|---|
| `Query<D, F>`, `iter`, `iter_mut`, `get`, `get_mut`, `single_mut` | yes | `get` builds a hash index lazily, once per run |
| `With`, `Without`, `Changed` | yes | `Changed` uses the real Bevy ticks; parity tests check it |
| `Res<Time>` | yes | other resources: add a `Resource` impl plus a host field |
| `Commands`: spawn, despawn, insert, remove | yes | spawn returns no `Entity` (it's deferred); use a marker component to find it next frame |
| `MessageWriter`, `MessageReader` | yes | one frame of latency |
| `Local<T>`, script-wide `State<T>`, `EntityMap<T>` | yes | guest memory only (design E) |
| `ParamSet`, `Query::iter_many`, observers, hooks, relationships | no | not needed for the workloads; possible later |
| Engine components | `Transform` only | one `UgcEngineComponent` impl each |

All twelve demo systems (`guests/demo-script/src/lib.rs`, 161 lines with
comments) read like their native counterparts, and four of them are
checked bit for bit against native Bevy (`ugc-host/tests/parity.rs`).

## Performance (prototype)

`cargo run --release -p ugc-host --example sdk_bench` times whole
`App::update()` frames. Set `UGC_TABLE_STAGING=0` to time the per-entity
path, and `UGC_DELTA=0` to turn delta staging off. Per-entity numbers are
from an earlier session. The default column is the median of 6 runs
alternated with the previous commit in one session. Raw numbers are in
`experiments/results/phase4_sdk_bench_table.md`.

| Workload | N | per-entity staging | default (table-direct + delta) |
|---|---|---|---|
| W1 read-only | 10k | 28.0× | 2.6× |
| W2 integrate | 10k | 13.8× | 3.8× |
| W3 1 % writes | 10k | 13.6× | 2.2× |
| W5 B2 | 10k | 16.4× | 3.1× |
| W1 read-only | 100k | 10.6× | 1.5× |
| W2 integrate | 100k | 14.5× | 3.0× |
| W5 B2 | 100k | 14.4× | 3.2× |
| W5 E (dense `EntityMap`) | 100k | 13.8× | 3.5× |

- The guest loop itself runs at about 1× native.
- At 100k entities, what remains is memory bandwidth: copying and
  validating every written `Transform` (40 guest bytes against 48 in
  Bevy). Doing better means moving fewer bytes, which is the D2 path
  (`DUAL_PATH.md`).
- D2 has since been built and measured on branch `research/d2-zero-copy`
  (RESULTS.md, Phase 6). It runs at 9–30× native, because each builtin
  call keeps Wasmtime's epoch and instance-flag checks. It is not part of
  this integration plan; nothing here depends on it.

## Operational defaults (`UgcConfig`)

| Setting | Default | Why |
|---|---|---|
| Epoch tick / run budget | 1 ms / 20 ticks | A spinning script is stopped in ≤ 20 ms and disabled (tested) |
| Load budget | 500 ticks | Covers instantiation, the start function and metadata |
| Linear memory | 32 MiB | `StoreLimits`; growth past it fails and the allocator traps |
| Wasm stack | 256 KiB | Engine-stack recursion traps with "call stack exhausted" |
| Rows per query | 1 Mi | More are left out and counted |
| Command stream | 1 MiB, 4096 commands per run | Longer streams are dropped whole; more commands are truncated and counted |
| Live spawned entities per script | 10 000 | Spawn spam is capped (tested) |
| Messages per channel per frame | 4096 | Excess messages are dropped and counted |
| Transform bounds | translation ≤ 1e7, scale ≤ 1e4, finite, quaternion renormalized when not unit length | NaN/Inf/degenerate writes are rejected (tested) |
| Table staging / delta staging | on / on | Fast paths. Delta staging trusts Bevy change detection (see step 4); `tests/delta.rs` checks it bit for bit against full staging under churn |
