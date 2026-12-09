# RESULTS: Wasm scripting data paths for a Bevy ECS

Status: **Phases 1–3 done, Phase 4–6 paused for a decision** (see "Decision needed" at the end).
Everything lives in `experiments/` on branch `research/find-best-ecs-path`. No production code was touched.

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

## Interim decision (pending your answer below)

| Criterion (weight) | A | B2 + E | C2 + E | D/D2 |
|---|---|---|---|---|
| Speed 35 % (dense W1/W2/W5 at 10k) | 37–100× | **3.5–6.7×** | 20–45× | 19–32× |
| Memory 25 % | best (no staging) | +1 staging copy of hot columns | +1 host staging copy | **best (zero copy)** |
| Ergonomics 30 % | same SDK surface for all (the SDK hides the data path) | | | |
| Portability 10 % | core module, simplest | **core module, Pulley OK** | needs components + builtins | needs components + builtins; layout tied to Bevy's |
| Safety (gate) | pass (host checks) | pass (no host imports at all: re-entrancy impossible) | builtin is in the TCB | builtin is in the TCB, plus raw pointers into Bevy tables |

**Recommendation: B2 + E.** Stage engine components into guest linear memory with contiguous-slice packing and dirty or `set_if_neq` write-back; keep script-only components in guest memory; use core modules, epoch interruption, the pooling allocator, a `ResourceLimiter`, and a 64 KiB guest stack.

Keep D2 as a later optimization for very large, sparse-write workloads, if Wasmtime stops emitting epoch checks for inlined, loop-free callees. That's worth raising upstream.

## Decision needed

The plan says to stop and ask when a phase's result goes against its assumptions. This one does: the expected winner (C2 + E) is 5–10× slower than B2 on dense workloads in Wasmtime 51 once epoch interruption is on. It also needs the component model, which costs ~10× more per call.

Before building the Phase 4–5 prototypes (`ugc-sdk`, `ugc-host`, `ugc-builtin`, safety suite), please confirm the data path:

1. **B2 + E (recommended):** core modules, no builtin. `ugc-builtin` would shrink to a stub; the fuzz target would cover the host staging code instead.
2. **D2 + E:** zero-copy builtin, as the plan expected. Slower today, but lowest memory.
3. **Both behind one SDK:** the SDK surface is identical; the host picks per platform. This is the most work.

## Dead ends and notes

- The naive per-entity `Option<…>` pack query cost ~2× the contiguous version. The integer division per row (`i / group`) was part of it.
- `QueryState::iter().count()` to size buffers cost 56 µs at 100k; table lengths are O(tables).
- `FilteredEntityMut` (Bevy's dynamic query item) has no contiguous access in 0.20. A dynamically built script system has to reach table columns through `UnsafeWorldCell`/storages, or fall back to per-entity `get_by_id`. This is the main integration risk for the Phase 4 host plugin.
- Component pooling limits: each component instance uses several core instances (guest, builtin, adapter shims). Size `total_core_instances` at about 4× the script count.
- `nosignals` with pooling needs `memory_reservation` ≥ the max memory size. Guard size 0 plus `signals_based_traps(false)` still gives explicit checks.
