# RESULTS: Wasm scripting data paths for a Bevy ECS

Status: **done.** The data path chosen after Phase 3 was **B2 + E**, with a writeup on also running D2 behind the same SDK (`DUAL_PATH.md`). Prototypes and the safety gate are built and pass; integration steps are in `INTEGRATION.md`.
Everything lives in `experiments/` on branch `research/find-best-ecs-path`. No production code was touched. Branch `research/d2-zero-copy` adds a working D2 backend behind the same SDK (Phase 6): it is safe and passes the same tests, but runs at 9–30× native against B2's 1.2–4.7×.

**Bottom line**

- Scripts written against `ugc-sdk` look like native Bevy systems, and four of them produce bit-identical results to native (`ugc-host/tests/parity.rs`).
- Every hostile guest tried is contained: 20 hand-written attacks, 500 random guests, 400k fuzzed parser inputs, and 60k random calls into the builtin. No crash, no corrupted entity, no effect on other scripts.
- The guest side is fast (1–2× native inside the guest).
- Whole frames through the real plugin run at **1.5–4.2× native**, below the harness's 3.5–6.7×, even though the plugin also copies the whole `Transform` and validates every write, which the harness never did.
- Getting there took four steps, all measured:
  - Staging through Bevy's dynamic `FilteredEntityMut`: 12–28× native. That does a component lookup per entity per column.
  - Per-table column copies through `UnsafeWorldCell`: 7–11×.
  - Then collecting ids straight from matched tables, and converting and validating `Transform` in one monomorphized loop per table run: 3.4–5.5×.
  - Then delta staging: keep staged rows in the guest between frames and copy only rows that changed. Plus branchless validation and hoisted per-query pointers in the SDK: 1.5–4.2×.

## Setup

| Item | Value |
|---|---|
| Wasmtime | 51.0.1 (same as production `Cargo.toml` at 2e48c03) |
| Bevy | 0.20.1 (`bevy_ecs`, `bevy_transform`, `bevy_math`) |
| rustc | 1.97.0 (2026-07-07) |
| Guest target | `wasm32-unknown-unknown`, `opt-level=3`, `lto=fat`, `panic=abort`, 64 KiB stack |
| Machine | 4 vCPU Intel Xeon @ 2.1 GHz cloud VM, 15 GiB RAM, Linux 6.18, no `perf` |
| Method | Release build, headless `World` + one runner per design, 20 warm-up frames then 300 frames (60 at N=100k); median and p95 per frame. Single process run per cell; repeat runs vary by about ±15 % (for example W2/B2/100k measured 830–1078 µs across runs), so treat differences under ~20 % as noise. |

How to reproduce:

```bash
cd experiments
./build-guests.sh
cargo build --release
./target/release/scripting-bench --w W1,W2,W3,W4,W5,W6 --d native,A,B,B2,B2neq,C,Csoa,C2,D,D2,E --n 1000,10000,100000
./sweep.sh
```

Raw outputs (every column, including p95, memory and cold costs): `experiments/results/*.md`.

## What exists today (the "before")

- `runtime_sandbox` (commit 2e48c03) creates a default `Engine` and one `Store<()>`. The pack-loaded observer is empty, there is no host API, and epoch interruption is a TODO.
- `terobit_sdk` is a placeholder. Test modules are core modules (`cdylib`, `wasm32-unknown-unknown`).
- So there was no current implementation to measure. **Design A (fine-grained `Linker` host calls on a core module) stands in as the "before"**, because it is what the existing setup would grow into.

## Designs measured

| ID | What the harness does |
|---|---|
| Native | Plain Bevy query code. |
| A | Core module. Every field read/write is a `Linker` host function that looks up the entity in the `World`. |
| B | Host packs a staging `Vec`, `memory.write` into the guest, one call, `memory.read`, unpack. |
| B2 | Host packs directly into guest linear memory and unpacks directly from it (no host staging buffer). |
| B2neq | B2 with `set_if_neq`-style write-back. |
| C | Component. Compile-time builtin over a host staging buffer (AoS). `Csoa` uses the same buffer laid out as SoA. |
| C2 | C, plus NaN/Inf rejection and per-row dirty bytes in the builtin; only dirty rows are written back. |
| D | Component. The builtin points straight at Bevy table columns (zero copy, via Bevy 0.20 contiguous queries). |
| D2 | D, plus validation and dirty bytes; only dirty rows get their change tick set. |
| E | B2, but the script-defined `Health` lives only in guest memory (W5). |

Workloads are as in the plan: W1 read, W2 read-write, W3 1 % writes, W4 random access by handle, W5 three components, W6 1 % spawn/despawn, W7 1000 scripts × 10 entities, W8 frame globals only.
Every design computes the same result: the per-run checksum of all translations matches native (W4's native baseline uses an idiomatic two-phase read-then-write, so it differs slightly by design).

## Phase 2 results


**N = 10000**: median µs (× native)

| W | Native | A | B | B2 | C | C2 | D | D2 | E |
|---|---|---|---|---|---|---|---|---|---|
| W1 | 6 | 238 (37.30×) | 22 (3.38×) | 25 (3.90×) | 133 (20.80×) | 131 (20.47×) | 122 (19.07×) | 122 (19.02×) | — |
| W2 | 9 | 884 (99.94×) | 51 (5.80×) | 59 (6.66×) | 359 (40.62×) | 401 (45.28×) | 258 (29.15×) | 286 (32.26×) | — |
| W3 | 14 | 114 (8.34×) | 40 (2.92×) | 46 (3.34×) | 75 (5.46×) | 76 (5.57×) | 55 (4.00×) | 46 (3.31×) | — |
| W4 | 110 | 1163 (10.56×) | 91 (0.83×) | 84 (0.76×) | 322 (2.93×) | 453 (4.11×) | 426 (3.87×) | 484 (4.39×) | — |
| W5 | 15 | 871 (59.15×) | 64 (4.36×) | 52 (3.56×) | 447 (30.36×) | 473 (32.12×) | 315 (21.41×) | 448 (30.42×) | 60 (4.05×) |
| W6 | 37 | 47 (1.26×) | 46 (1.23×) | 44 (1.18×) | 41 (1.10×) | 41 (1.10×) | 44 (1.17×) | 44 (1.18×) | — |

**N = 100000**: median µs (× native)

| W | Native | A | B | B2 | C | C2 | D | D2 | E |
|---|---|---|---|---|---|---|---|---|---|
| W1 | 192 | 3014 (15.68×) | 590 (3.07×) | 472 (2.46×) | 1586 (8.25×) | 1617 (8.41×) | 1528 (7.95×) | 1496 (7.78×) | — |
| W2 | 234 | 9635 (41.15×) | 1122 (4.79×) | 1071 (4.57×) | 4101 (17.51×) | 4344 (18.55×) | 2761 (11.79×) | 3837 (16.38×) | — |
| W3 | 118 | 1435 (12.13×) | 984 (8.32×) | 827 (6.99×) | 954 (8.06×) | 1018 (8.60×) | 740 (6.26×) | 756 (6.39×) | — |
| W4 | 4286 | 22539 (5.26×) | 2098 (0.49×) | 1806 (0.42×) | 4634 (1.08×) | 6373 (1.49×) | 9472 (2.21×) | 10400 (2.43×) | — |
| W5 | 307 | 9398 (30.59×) | 1549 (5.04×) | 1208 (3.93×) | 3942 (12.83×) | 5359 (17.44×) | 4288 (13.96×) | 4759 (15.49×) | 884 (2.88×) |
| W6 | 472 | 695 (1.47×) | 923 (1.95×) | 842 (1.78×) | 764 (1.62×) | 769 (1.63×) | 592 (1.25×) | 694 (1.47×) | — |

**Where the time goes (N = 100k, µs)**

| W | design | total | in guest | host staging + commands |
|---|---|---|---|---|
| W1 | B2 | 472 | 166 | 306 |
| W1 | D | 1528 | 1397 | 130 |
| W2 | B2 | 1071 | 281 | 790 |
| W2 | D | 2761 | 2646 | 115 |
| W5 | B2 | 1208 | 308 | 900 |
| W5 | D | 4288 | 4122 | 166 |

**W3 change detection (N = 100k)**

| design | rows marked Changed / frame | frame µs |
|---|---|---|
| Native | 1000 | 118 |
| A | 1000 | 1435 |
| B2 | 100000 | 827 |
| B2Neq | 1000 | 896 |
| C | 100000 | 954 |
| C2 | 1000 | 1018 |
| D | 100000 | 740 |
| D2 | 1000 | 756 |

### Many scripts (W7, W8)

| Scripts | W7 B2 µs/frame | W7 D µs/frame | W8 A ns/call | W8 B2 ns/call | W8 C/D ns/call |
|---|---|---|---|---|---|
| 10 | 1.2 | 6.5 | 70 | 30 | ~450 |
| 100 | 16.6 | 63.7 | 120 | 37 | ~470 |
| 1000 | 528 | 1113 | 227 | 89 | ~890–930 |

A typed call into a core module costs 30–90 ns. **A call into a component export costs ~0.45–0.9 µs**, about 10× more, so 1000 component scripts spend ~0.9 ms per frame on calls alone.

### Memory per instance (W7 guest, pooling allocator, copy-on-write on)

| Design | RSS Δ KiB/instance (1000 instances) | Host heap KiB/instance | Guest linear KiB/instance | Code KiB (shared) | Instantiate µs |
|---|---|---|---|---|---|
| A | 6.8 | 7.0 | 128 | 19 | 5.4 |
| B2 | 18.4 | 7.0 | 192 | 44 | 8.4 |
| C | 10.6 | 11.0 | 128 | 56 | 8.4 |
| D | 10.5 | 10.7 | 128 | 56 | 10.4 |

- Linear memory is mostly reserved and untouched: RSS is what counts, and it is 7–18 KiB per instance.
- B2 additionally holds one staging copy of the hot columns in guest memory (12 B per entity per Vec3 column).
- Rust's default 1 MiB wasm stack showed up as 1088 KiB of linear memory per instance. Linking guests with `-zstack-size=65536` brought it to 128 KiB. **Do this in the real SDK.**
- Pulley: **~520 KiB host heap per instance**, which is the interpreter's own stack sized by `max_wasm_stack`. Capping it at 64 KiB drops it to ~72 KiB.

## Why the hypothesis (C2 + E within 1.5–3×) did not hold

1. **Builtin calls are inlined, but each inlined call keeps its overhead.** Disassembling the guest's W2 loop (`src/bin/dump.rs`) shows that each field access carries an **epoch check** (the callee's function-entry check survives inlining) plus the component adapter's **instance-flag check and restore**. Only then come the bounds check and the load. Measured on D/W2/10k, in-guest time: **253 µs with epoch → 83 µs with no interruption**, and **325 µs with fuel**. The safety gate requires an interruption mechanism, so this overhead stays.
2. **Inlining is necessary but not enough.** D/W2/10k in-guest: 325 µs with `Inlining::Yes`, 913 µs with `No`, 921 µs with `Intrinsics`.
3. **Fixed layouts barely help.** Baking stride and field offsets into the builtin as constants removed two loads per access, but intrinsic loads and stores share one alias region, so `ptr`/`len` are still reloaded after every store.
4. **Plain linear memory is fast.** In B2 the guest loop runs at 1.1–2.2× native, because Cranelift's guard-page bounds checks are free and the loop is ordinary Wasm. B2's remaining cost is host staging, which is memory-bandwidth bound at 100k (it touches the Transform column twice plus the staging buffer twice).
5. **Components cost ~10× more per call** than core modules (W8), and need a component wrapper the current toolchain doesn't produce.

Where D still wins: **zero staging memory** (guest linear 128 KiB versus 2.5 MiB for B2 at 100k), and sparse workloads (W3 6.3× versus B2's 7.0×; W6 best at 1.25×).

## Phase 3 sweep (summary)

| Knob | Result |
|---|---|
| `compiler_inlining` | Required for builtins (3× for D). No effect on B2 (no cross-module calls). |
| Interruption | B2/W2/10k in-guest: epoch 18.5 µs, fuel 17.6, none 14.9. **Epoch costs about 20 % on staging designs and ~3× on builtin designs.** Fuel is no better than epoch. |
| Signals vs explicit bounds checks | B2/W2/100k 1028 µs vs ~1040 default. Within noise: explicit checks are viable where signals aren't. |
| Pooling vs on-demand, CoW | Instantiation 5–10 µs per instance either way. Per-instance RSS within noise. Pooling mainly helps cap memory up front. |
| `ResourceLimiter` | No measurable cost. B2/W2/10k: 44.0 µs with the limiter, 58.7 µs without in the same sweep, which is noise in the other direction; never slower. |
| Wasm SIMD in guest | No gain: LLVM doesn't vectorize the 3-wide AoS loop. |
| Typed slice vs per-field access (guest) | No gain at these sizes. |
| SoA vs AoS staging | SoA was slower in every C case (W2/100k 5.0 ms vs 4.1 ms). |
| **Pulley** | **Compile-time builtins and intrinsics work under Pulley** (spike: correct results, OOB traps). Pulley is ~50–100× native on dense loops (B2/W2/10k 1.2 ms, A 7.0 ms). It's fine for light per-frame logic on iOS, not for 10k-entity loops. |
| Host packing | Contiguous slices (Bevy 0.20 `contiguous_iter`) instead of a per-entity `Option<…>` query: B2/W2/100k 1.83 ms → 1.07 ms. |

Change detection (W3): writing every row back marks all 100k rows `Changed`. `set_if_neq` (B2neq) and dirty bits (C2/D2) both bring it to the true 1000 rows. Dirty bits cost nothing extra in D2; compare-before-write costs ~8 % in B2.

## Decision

Phase 3 contradicted the plan's expected winner (C2 + E), so I stopped and asked. The answer: **build B2 + E, and write up how to implement both B2 and D2 behind the SDK.**

| Criterion (weight) | A | B2 + E | C2 + E | D/D2 |
|---|---|---|---|---|
| Speed 35 % (dense W1/W2/W5 at 10k) | 37–100× | **3.5–6.7×** | 20–45× | 19–32× |
| Memory 25 % | best (no staging) | +1 staging copy of hot columns | +1 host staging copy | **best (zero copy)** |
| Ergonomics 30 % | same SDK surface for all (the SDK hides the data path; see Phase 4) | | | |
| Portability 10 % | core module, simplest | **core module, Pulley OK** | needs components + builtins | needs components + builtins; layout tied to Bevy's |
| Safety (gate) | pass (host checks) | pass (no host imports at all: re-entrancy impossible) | builtin is in the TCB | builtin is in the TCB, plus raw pointers into Bevy tables |

## Phase 4: prototypes

| Crate | What it is | Lines |
|---|---|---|
| `ugc-sdk` | Guest SDK: `Query` with `iter`/`iter_mut`/`get`/`get_mut`, `Ref`/`Mut` items, `With`/`Without`/`Changed`, `Res<Time>`, `Commands`, `MessageWriter`/`MessageReader`, `Local`, script-wide `State`, `EntityMap` (E, dense), `Transform`/`Vec3`/`Quat` mirrors | 1272 |
| `ugc-sdk-macros` | `#[system]` (generates the metadata and run exports), `#[derive(Component)]`, `#[derive(Message)]` (compile-time checks for `repr(C)`, all-`Pod` fields, no padding) | 149 |
| `ugc-host` | `UgcScriptingPlugin`; `meta.rs` and `cmds.rs` parsers; one real Bevy system per script system via `QueryParamBuilder` + `FilteredEntityMut` | 1513 |
| `ugc-builtin` | The D2 builtin (unchanged from Phase 2) and its layout contract; used only by the bench and its fuzz test | — |
| `guests/demo-script` | W1–W9 written against the SDK | 161 |
| `guests/hostile-sdk` | 8 hostile systems written against the SDK | 93 |

How a frame works:

1. The host collects each query's matching entities, honouring `Changed` via real Bevy ticks.
2. It asks the guest for buffers (`ugc_prepare`), bounds-checks every pointer the guest returns, and packs the data in. Engine components go through a converter; script components are raw bytes.
3. The system runs under an epoch deadline.
4. The host writes back only rows the guest marked dirty. Engine components are validated first.
5. It parses the command and message stream and queues it for the next sync point, with ownership checks and caps.

A trap anywhere discards the whole run and disables the script.

Design points that came out of building it:

- **No imports at all.** The ABI is exports only: the host calls the guest, never the reverse. Re-entrancy and host-function attack surface are gone by construction.
- **Script components are real Bevy components.** They're registered with `ComponentDescriptor` as `script:<module>:<Name>`. Engine systems, other tools and `Changed` see them like any component.
- **Access is real.** Each script system declares its true reads and writes to Bevy's scheduler, so different scripts run in parallel with each other and with engine systems where access allows. Conflicting queries are rejected at load (Bevy would panic).
- **Query items are guards** (`Ref<T>`, `Mut<T>`), so the same script source can later run on the zero-copy path (`DUAL_PATH.md`).

**Parity** (`cargo test -p ugc-host --test parity`, 12 tests):

- W2, W4 and W5 match native Bevy bit for bit after 30–120 frames, including `Health` as a script component. W5-E matches on `Transform`.
- W3 + W9 shows change detection is exact: only the 1 % of rows the script wrote, plus rows the host edited, read as `Changed`.
- W6 keeps 1000 owned entities through 50 frames of churn.
- W7 delivers exactly 27 messages in 10 frames.
- All 12 systems load and run together.
- With entities split over two tables and holes from despawns, W5 still matches native bit for bit on both staging paths.
- W4 depends on iteration order, and Bevy doesn't specify one: two worlds with different histories iterate tables in different orders. The per-table path stages rows in table-id order, then row order. Across tables, W4 is therefore checked against a plain-Rust replay in exactly that order on the same world, and it matches bit for bit.

**Speed through the real plugin** (`ugc-host/examples/sdk_bench.rs`, whole `App::update()`; median of 3 interleaved runs, raw in `results/phase4_sdk_bench_table.md`):

| Workload | N | native µs | per-entity staging | per-table v1 | **per-table v2 (default)** | harness B2 |
|---|---|---|---|---|---|---|
| W1 read-only | 10k | 8 | 28.0× | 18.9× | **5.5×** | 3.9× |
| W2 integrate | 10k | 30 | 13.8× | 10.6× | **4.0×** | 6.7× |
| W3 1 % writes | 10k | 16 | 13.6× | 7.9× | **3.4×** | 3.3× |
| W5 B2 | 10k | 39 | 16.4× | 10.4× | **4.5×** | 3.6× |
| W5 E | 10k | 38 | 13.3× | 8.2× | **3.9×**¹ | 4.1× |
| W1 read-only | 100k | 162 | 10.6× | 6.5× | **3.9×** | 2.5× |
| W2 integrate | 100k | 324 | 14.5× | 7.1× | **5.1×** | 4.6× |
| W3 1 % writes | 100k | 162 | 13.9× | 10.4× | **4.5×** | 7.0× |
| W5 B2 | 100k | 431 | 14.4× | 7.4× | **4.8×** | 3.9× |
| W5 E | 100k | 432 | 13.8× | 12.4× | **4.2×**¹ | 2.9× |

¹ With the dense `EntityMap`, from a later run (`results/phase4_sdk_bench_table.md`). The hash-map version measured 4.8× and 7.0×.

**Delta staging (current default)**, against the previous column's code: medians of 6 alternating runs per side in one session (raw in `results/phase4_sdk_bench_table.md`):

| Workload | N | native µs | before | **after** | after, range of 6 runs |
|---|---|---|---|---|---|
| W1 read-only | 10k | 8 | 4.8× | **2.6×** | 1.5–2.9× |
| W2 integrate | 10k | 23 | 5.3× | **3.8×** | 3.7–4.7× |
| W3 1 % writes | 10k | 15 | 3.3× | **2.2×** | 1.7–3.4× |
| W5 B2 | 10k | 30 | 5.3× | **3.1×** | 2.2–4.7× |
| W5 E | 10k | 30 | 4.9× | **4.2×** | 3.5–5.9× |
| W1 read-only | 100k | 208 | 3.5× | **1.5×** | 1.3–1.9× |
| W2 integrate | 100k | 354 | 4.7× | **3.0×** | 2.8–3.9× |
| W3 1 % writes | 100k | 157 | 5.3× | **2.8×** | 2.4–3.6× |
| W5 B2 | 100k | 428 | 5.7× | **3.2×** | 2.5–3.8× |
| W5 E | 100k | 416 | 4.8× | **3.5×** | 3.3–4.6× |

The before column differs from the table above because this session's native times differ; that's why both sides ran in the same session.

The per-table v1 column comes from the previous commit's run, a different session on the same machine. Native varies by up to ~30 % between sessions, so compare ratios, not µs.

How the per-table path works (`UgcCells` and `SysCtx::stage_run_apply` in `ugc-host/src/lib.rs`):

- A custom `SystemParam` hands the script system an `UnsafeWorldCell` while declaring no access of its own. The system's `Query<FilteredEntityMut>` params already declare the real access, so the scheduler stays correct.
- Each script query also keeps a private `QueryState` with the same terms. Each run it is refreshed (`update_archetypes_unsafe_world_cell`) and lists the matched tables. A query takes this path only when every term, filters included, is table-stored, so whole tables match.
- Entity ids come straight from each table's `entities()` slice. A `Changed` filter is a scan over the column's change-tick slice. Staged rows are kept as runs (table, first row, length).
- Per run and column, script components are one `memcpy`. Engine components go through one monomorphized function per type (`pack_run_t`/`unpack_run_t`), so the `Transform` converter and validator inline into the loop.
- Dirty rows are written straight into the column, with the row's change tick and the column's summary tick set.
- Queries with sparse-set terms keep the per-entity path (`UgcConfig::table_staging = false` forces it everywhere).
- The guest sees rows in table-id order, then row order. Bevy doesn't specify query order, so scripts mustn't rely on it either way.

**Delta staging** (`UgcConfig::delta_staging`, on by default):

- The guest's staging buffers survive between runs, as long as the row count, the buffer addresses and the table runs stay the same.
- Each run, pack compares each table run's entities with the guest's copy, as raw bytes. If they differ, the run is copied in full. Otherwise only rows whose change tick is newer than the last staging are copied, found by a chunked scan of the tick slice.
- Rows the script itself wrote last run carry exactly that tick, and the guest already has them, so they're skipped. If the host adjusted or rejected a write during validation, it writes the column's value back into the guest at write-back. That keeps the guest's copy exact.
- If another query in the same system writes the same component, rows carrying that tick are recopied too. Today's conflict check rules that case out, but the code handles it anyway.
- `Changed` queries and the per-entity path always stage in full.
- The one semantic cost: a write made with Bevy's `bypass_change_detection` isn't seen by scripts until that row changes again. Turn the flag off if the game relies on that.
- `tests/delta.rs` runs W2, W5 and W5-E with delta staging on and off and requires bit-identical results. Meanwhile native systems write engine and script components before and after the script, despawn and spawn (including same-count churn that keeps table lengths and swaps rows), move entities between tables, and set non-unit rotations. Breaking the entity comparison, the tick scan or the tick window each makes it fail.

Other changes in the same step:
- `Transform` validation is one integer compare per float on the bits with the sign masked off. NaN and infinities sort above any finite limit, so that covers "finite and in bounds", and the ten checks vectorize. `unpack_run_t` at 10k rows went from ~51 to ~41 µs.
- Dirty script-component rows are copied in maximal segments.
- The SDK resolves column pointers once per query (`QueryData::state`), as Bevy's fetch state does. The `u8` dirty-flag stores may alias anything, so per-row reloads could not be hoisted out of the loop.

Where the time goes now, W2 (µs per run, medians):
- At 10k: pack 8, guest 28, write-back 54.
- At 100k: pack 146, guest 320, write-back 714.

At 100k it's memory bandwidth: a plain 4.8 MB `memcpy` takes ~300 µs on this VM. Pack is mostly reading the entity and tick arrays back from DRAM, and write-back moves ~14 MB.

Two side effects:
- W5-E's guest time rose ~20 % at 100k: its staging buffers are no longer hot in cache when it runs, because pack no longer rewrites them.
- W3's write-back at 100k rose from ~90 to ~120 µs, for the same reason.

The pack savings are larger in both cases. Going further means moving fewer bytes, which is the zero-copy D2 path (`DUAL_PATH.md`).

`EntityMap` is now a dense array indexed by entity index, with the generation stored beside each value; it was a hash map. W5-E's guest time at 100k fell from 1.9 ms to 0.66 ms (median of 3), against ~0.3 ms for the harness's plain dense array, which had no generation check and no `Option` per slot.

- A despawned entity's slot is never returned, because its generation no longer matches.
- Its value stays until Bevy reuses the index. Bevy 0.20 hands freed indices back 128 at a time and reuses them before minting new ones, so the array stays bounded by peak live entities plus ~128.
- A parity test pins both Bevy's bit layout and that reuse behaviour.

Two micro-fixes went in along the way:

- `Transform` is decoded with one unaligned array read.
- Unit quaternions are no longer renormalized on every write-back, which also stops their bits drifting each frame.

**Cold costs** (`results/phase4_load_cost.md`): compiling the 74 KiB demo script takes 27 ms; loading it precompiled takes 0.13 ms. `load_script` with 12 systems is ~26 ms, nearly all of it compiling, so production should cache compiled modules.

**Ergonomics.** Script systems read like native ones (side-by-side in `INTEGRATION.md`). The two differences an author meets:

- `Commands::spawn` returns no `Entity`.
- Messages arrive one frame later.

## Phase 5: safety gate

All of these run in `cargo test --release -p ugc-host -p ugc-builtin` (37 tests, ~5 s).

| Attack | Where | Result |
|---|---|---|
| Module imports a host function | `hostile.rs` | refused at load |
| `memory64` module | `hostile.rs` | refused at load |
| Metadata pointer out of bounds, length too large, garbage text, bad layout/kind/name, wrong system name | `hostile.rs` | refused at load with a specific error |
| Wrong size for an engine component, unknown engine component, conflicting queries | `hostile.rs` | refused at load |
| Infinite loop in the start function or in metadata | `hostile.rs` | interrupted by epoch, load fails in < 2 s |
| `ugc_prepare` returns 0, an out-of-bounds table, a wrong row count, out-of-bounds column or dirty pointers | `hostile.rs` | script disabled after one run; world untouched |
| Entity, data and dirty buffers all aliased, filled with NaN bytes or 1.0f | `hostile.rs` | every NaN write rejected (300/300); finite ones validated and renormalized |
| Globals or out pointers out of bounds | `hostile.rs` | disabled; world untouched |
| Command stream over the size cap; valid command followed by garbage | `hostile.rs` | dropped whole, counted, script keeps running |
| `memory.grow` until refused | `hostile.rs` | capped at 32 MiB |
| SDK: NaN/Inf/zero-quaternion `Transform` writes | `hostile.rs` | 900/900 rejected; world untouched |
| SDK: despawn/remove/overwrite entities it doesn't own | `hostile.rs` | 2700/2700 commands refused |
| SDK: forged and stale entity handles | `hostile.rs` | harmless; no engine entity changed |
| SDK: spawn spam | `hostile.rs` | 4096 commands per run, live cap 10 000 |
| SDK: infinite loop next to a well-behaved script | `hostile.rs` | spinner stopped in its first run (≤ 20 ms) and disabled; the other script ran all 5 frames |
| SDK: shadow-stack overflow, engine call-stack exhaustion, allocation bomb, panic | `hostile.rs` | all trap cleanly and disable only that script |
| Re-entrancy | by construction | impossible: no imports |
| Metadata parser, 200k mutated inputs | `fuzz.rs` | no panic; every accepted input is within limits |
| Command parser, 200k random/structured streams | `fuzz.rs` | no panic; caps respected |
| 500 random raw guests (random tables, pointers, memory contents, command streams aimed at real entities), run against one live world | `fuzz.rs` | host never panicked; every original entity kept a valid `Transform`; 338 guests disabled themselves |
| D2 builtin, 60k random `(op, col, row, field, value)` calls over plain, validating and fixed-layout builds, canary-guarded host buffers | `ugc-builtin/tests/fuzz.rs` | no out-of-bounds read or write; ~52 % of calls trapped as they should |

Trusted computing base for B2:

- Wasmtime (the compiler and runtime, epoch interruption, `StoreLimits`).
- The host copy code in `ugc-host/src/lib.rs`. It only touches guest memory through `range()`-checked slices and never forms a Rust reference into it. Its `unsafe` code is all on the Bevy side: typed access to engine components, raw column reads and writes on the per-table path, change-tick writes, registering script components with `ComponentDescriptor`, and `insert_by_id`. None of it takes a pointer from the guest; every column pointer comes from Bevy's own tables, at rows Bevy just reported.
- `UgcCells`, the access-free world cell behind per-table staging. It is sound only because each script system's own queries declare the access it uses (argument in its doc comment). This is the piece to review hardest.
- The `UgcEngineComponent::read` validators.

Not in the TCB: the SDK, the macros, anything in guest memory.

D2 would add the builtin and Wasmtime's compile-time builtins and unsafe intrinsics (`DUAL_PATH.md` section 6).

## Phase 6: D2 zero-copy through the SDK (branch `research/d2-zero-copy`)

`DUAL_PATH.md` is now built. The same `demo-script` source compiles to either backend (`--features ugc-sdk/backend-direct` selects D2). The host detects a D2 module by its `ugc:ecs/data` imports, wraps it into a component (`wit-component`), and compiles it together with the trusted builtin. Each run points descriptors at Bevy's table columns, then stamps change ticks for dirty rows and repairs out-of-range engine values after the run.

| Piece | Where |
|---|---|
| Builtin (`rows`, `info`, `get-u32`, `get-row`, `set-u32`) and descriptor layout | `ugc-builtin/src/direct.rs` |
| SDK backend: `Ref`/`Mut` as local copies, writes of changed words on `Mut` drop | `ugc-sdk/src/direct.rs` |
| Host: componentize, compile, descriptors per table, ticks and fix-up even on trap | `ugc-host/src/direct.rs`, `direct_run_apply` in `ugc-host/src/lib.rs` |
| D2-only raw-guest safety tests | `ugc-host/tests/direct.rs` |

**Tests.** `UGC_TEST_BACKEND=direct` runs parity, delta and hostile against the D2 build. Every check passes: parity 12, delta 3, hostile 20. The parity tests that use features D2 refuses (message readers, `Changed`, per-entity staging) check for a clear load error instead. `tests/direct.rs` adds 12 raw-guest cases:
- NaN or Inf traps before landing.
- Writes before a trap stay and get change ticks.
- A huge translation or a zero quaternion is repaired and counted.
- Out-of-range rows, empty or masked slots, and stores to read-only columns trap.
- A `get-row` return area past the end of guest memory traps.
- A second guest memory and foreign imports are refused at load.

Mutation checks (no tick stamping, no repair, no NaN check in the builtin) each fail at least one test.

**Performance** (`experiments/results/phase6_d2_sdk_bench.md`, two alternated runs each, × native):

| W | N | B2 | D2 |
|---|---|---|---|
| W1 read-only | 10k | 1.4–3.1× | 30× |
| W2 integrate | 10k | 3.7–4.4× | 33–37× |
| W3 1 % writes | 10k | 1.8–2.3× | 32–35× |
| W5 B2 | 10k | 3.0× | 24–28× |
| W1 read-only | 100k | 1.2–1.8× | 8.8–9.0× |
| W2 integrate | 100k | 3.0–3.1× | 24–25× |
| W3 1 % writes | 100k | 1.6–2.8× | 24–30× |
| W5 B2 | 100k | 3.2–3.7× | 23–26× |
| W5 E | 100k | 2.9–4.7× | 24–28× |

Host-side time is now near zero (descriptors: ≤ 9 µs; fix-up and ticks: about 1 ms for 100k dirty `Transform`s). All the time moved into the guest:

- **Each builtin call costs about 4–5 ns.** After inlining, every call keeps the epoch check and the component adapter's instance-flag check and restore (Phase 2), plus about 5 descriptor loads. B2 does the same read as one plain load.
- **The SDK API makes it worse.** `&T` and `&mut T` give the author a whole value, so the SDK copies every word of the component. W1 reads 3 `Transform` fields but loads 10 words. The Phase 2 harness's D read single fields, which is why it measured W1 at 8× and the SDK path first measured about 25×.
- **Batching helps, but not enough.** `get-row` returns all 16 words of a row in one call: one bounds check, unchecked loads, then a copy through the lift adapter. That brought W1 from 5.2 ms to 2.4 ms. It still costs about 24 ns, the price of five `get-u32` calls, so the SDK uses it only for components of 6 or more words. W2 went from 11.9 to 8.6 ms.
- **D2 no longer wins at sparse writes.** In the harness, D won W3 (6.4× vs 7.0×) because B2 copied every row in and out. B2's delta staging removed that cost, and D2 still reads every row through the builtin.

**Load cost.** D2 load takes 87.5 ms against B2's 28.1 ms for the same four systems. The extra time goes to componentizing and compiling with the builtin.

**Semantics and limits** (all refused at load with a clear message):
- No message readers.
- No `Changed` filters: rows are visited in place, so the dirty bits B2 uses for `Changed` don't exist.
- Components must be whole 4-byte words, at most 64 bytes.
- At most 64 descriptor slots per system, 256 directory words, and 128 queries.
- Table storage only.
- Engine components need a word map (`direct_words`).
- Writes land in place, so a trap leaves the writes made before it (with ticks and repairs). B2 drops the whole run.

**Verdict.** D2 works and is contained, but it is 5–15× slower than B2 on every workload measured. It is only worth reconsidering if Wasmtime drops the per-call epoch and flag checks for inlined, loop-free builtins. Without those checks, Phase 2 measured D/W2/10k in-guest at 83 µs instead of 253 µs. Its one remaining advantage is no staging memory.

## Recommendation

1. **Ship B2 + E** through the SDK as prototyped. Table-direct and delta staging are in, and whole frames run at 1.5–4.2× native. What's left from `INTEGRATION.md` step 4 is reviewing `UgcCells` (unsafe code) and handling `changed_by` tracking.
2. Keep `Ref`/`Mut` guard items so script source stays independent of the data path.
3. Don't ship D2 now. Phase 6 built it behind the SDK (`research/d2-zero-copy`): it is safe but 9–30× native, and delta staging took away the sparse-write case it used to win. Keep the branch for when item 4 lands.
4. Ask Wasmtime upstream whether epoch checks can be dropped for inlined, loop-free builtin callees. That is what keeps D2 at 9–30× today.

## Dead ends and notes

- The naive per-entity `Option<…>` pack query cost ~2× the contiguous version. The integer division per row (`i / group`) was part of it.
- `QueryState::iter().count()` to size buffers cost 56 µs at 100k; table lengths are O(tables).
- `FilteredEntityMut` (Bevy's dynamic query item) has no contiguous access in 0.20. A dynamically built script system has to reach table columns through `UnsafeWorldCell`/storages, or fall back to per-entity `get_by_id`. This is the main integration risk for the Phase 4 host plugin.
- Component pooling limits: each component instance uses several core instances (guest, builtin, adapter shims). Size `total_core_instances` at about 4× the script count.
- `nosignals` with pooling needs `memory_reservation` ≥ the max memory size. Guard size 0 plus `signals_based_traps(false)` still gives explicit checks.
