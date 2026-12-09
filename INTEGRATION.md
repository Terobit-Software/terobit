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
4. **Fast staging (3–5 days, needed before shipping).** The plugin stages
   through `FilteredEntityMut::get_by_id`/`get_mut_by_id` per entity per
   column. That's correct but costs 17–22 ns per entity per column; see
   "Performance" below. Stage per table instead, so each column is found
   once per table and copied as a contiguous run, the way the harness's
   B2 runner does:
   - **Preferred:** upstream a contiguous iterator for `FilteredEntityMut`
     to Bevy (0.20 has `contiguous_iter` for static queries only).
   - **Otherwise:** in a custom `SystemParam` that declares the same access
     as the built `Query`, walk the query's matched tables through
     `UnsafeWorldCell::storages()` and copy whole column slices. Set
     change ticks per dirty row.

   Target: the harness's B2 figures (W2 at 10k: 59 µs versus 454 µs now).
5. **Engine components (2–3 days, then ongoing).** For each engine
   component scripts may touch, implement `UgcEngineComponent` (layout,
   `write`, a validating `read`) and register it. Only `Transform` exists
   today. Start with the components the first UGC packs need. Each one is
   part of the safety review: `read` decides what reaches the ECS.
6. **Dense `EntityMap` (1 day).** The prototype's `EntityMap` is a hash
   map. W5-E spends 2.5 ms in the guest at 100k entities, against 0.3 ms
   for the harness's dense E. Switch to a sparse set keyed by entity index
   with a generation check, and add an automatic despawn sweep. Simplest:
   the host passes despawned script-visible entities once per frame
   through an `ugc_despawned` export.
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

**Total: about 3–4 weeks** to production quality, including step 4. Add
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

## Performance (prototype, before step 4)

`cargo run --release -p ugc-host --example sdk_bench` times whole
`App::update()` frames; raw output is in
`experiments/results/phase4_sdk_bench.md`. Times are mean µs per run.

| Workload | N | native | script | ratio | collect | pack | guest | write-back |
|---|---|---|---|---|---|---|---|---|
| W1 read-only | 10k | 8 | 151 | 19.6× | 35 | 108 | 16 | 0 |
| W2 integrate | 10k | 23 | 454 | 19.9× | 36 | 173 | 31 | 217 |
| W3 1 % writes | 10k | 15 | 161 | 10.8× | 27 | 89 | 17 | 39 |
| W5 B2 | 10k | 24 | 582 | 24.0× | 34 | 216 | 42 | 299 |
| W2 integrate | 100k | 316 | 3684 | 11.7× | 352 | 1514 | 309 | 1826 |
| W5 E (hash map) | 100k | 415 | 6624 | 15.9× | 374 | 1604 | 2473 | 1991 |

The guest column is in line with the harness's B2 (the guest loop runs at
1–2× native). The gap is host staging through `FilteredEntityMut`, which
is step 4. The harness shows what per-table staging gets: W2 at 6.7× (10k)
and 4.6× (100k).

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
| Transform bounds | translation ≤ 1e7, scale ≤ 1e4, finite, quaternion renormalized | NaN/Inf/degenerate writes are rejected (tested) |
