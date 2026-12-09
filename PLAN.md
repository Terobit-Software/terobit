# Plan: Fast, low-memory, Bevy-native Wasm scripting for UGC

Agent: Claude Code, working in the user's repo.
Goal: find, prove with benchmarks, and prototype the best design for running untrusted UGC scripts (Wasm, Wasmtime) against a Bevy ECS world. Judge every design on:

1. **Speed.** Average frame cost of script work, measured as a ratio to an equivalent native Bevy system.
2. **Memory.** Average extra resident memory per script and per scripted entity. The target is negligible.
3. **Ergonomics.** Script code should read like native Bevy: `Query`, `Res`, `Commands`, `Changed<T>`, events.
4. **Safety.** A hard gate, not a trade-off. Any design that lets a guest read or write host memory outside what it was granted, crash the host, or hang a frame is rejected.

Output: `RESULTS.md` with numbers, a decision with justification, and a working prototype crate, plus a short integration proposal for the real codebase.

---

## 0. Ground rules for the agent

- **Read before writing.** Map the existing scripting code first: Wasmtime version, Bevy version, guest toolchain, current host API, and how scripts are loaded and scheduled.
- **Do all experiments in a new workspace crate** (`experiments/scripting-bench/`) or a branch. Do not refactor production code until Phase 6, and ask the user before you do.
- **Pin versions.** Record exact `wasmtime`, `bevy`, `rustc` and guest-target versions in `RESULTS.md`.
- **Verify APIs against current docs, not memory.** Wasmtime and Bevy change quickly. In particular, check:
  - `wasmtime::CodeBuilder::compile_time_builtins_*`, `expose_unsafe_intrinsics`, the `compile-time-builtins` feature, and `Config::compiler_inlining`. Find out which version added each, and whether they work with Pulley (the interpreter, needed for iOS).
  - The Bevy dynamic-query and system-building APIs: `QueryBuilder`, `FilteredEntityMut`, `SystemParamBuilder`, `ComponentDescriptor`, and dynamic resources. Note what the pinned Bevy version supports.
- **Benchmark honestly.** Use release builds, warm-up, and several runs. Report median and p95 (`criterion` for micro-benchmarks, a headless Bevy `App` with fixed iteration counts for macro-benchmarks). Record the machine and OS.
- **Log as you go.** Append findings and dead ends to `RESULTS.md`.
- **Stop and ask the user** if a phase's result goes against this plan's assumptions, or if any step needs changing production code or adding a large dependency.

## 1. Open questions to ask the user first (assume the defaults if no answer)

| Question | Default assumption |
|---|---|
| Guest languages creators will use | Rust first; keep the ABI language-neutral (WIT) |
| Target platforms | Windows, macOS, Linux now; Android and iOS later (Pulley on iOS) |
| Scale targets | Up to 100k scripted entities, up to 1,000 script instances, 60 Hz |
| Script model | World-level systems (Bevy-style), not one instance per entity |
| Multiplayer, determinism, server authority? | Not required now, but don't rule it out |
| Are scripts core modules or components today? | Find out from the code |

## 2. Phase 1: Baseline and harness

- [ ] Build the benchmark harness: a headless Bevy app, a set of workloads, and a metrics collector.
- [ ] **Workloads** (each with a native Bevy system as the reference baseline):
  - W1: read-only iteration over `Transform` (N entities)
  - W2: read-write on every entity (e.g. move by velocity)
  - W3: sparse writes (~1% of entities change)
  - W4: random access by `Entity` handle (e.g. follow a target)
  - W5: multiple components (`Transform`, `Velocity`, script-defined `Health`)
  - W6: structural changes (spawn/despawn ~1% per frame)
  - W7: many tiny scripts (1,000 instances × 10 entities each)
  - W8: frame globals only (`dt`, time, input), no entities
- [ ] **Sizes:** N ∈ {1k, 10k, 100k}; script counts ∈ {1, 10, 100, 1000}.
- [ ] **Metrics:**
  - Time: script-system time per frame (median, p95), and the ratio to the native baseline
  - Memory: per-instance resident memory (RSS), linear-memory size, host staging bytes, compiled code size, and pooling allocator footprint. Separate virtual reservation from resident memory (guard regions inflate virtual size, not RSS). Measure with a counting global allocator plus `/proc/self/status` or `memory-stats`.
  - Cold costs: compile time, instantiation time, first-frame time
  - Host↔guest crossings per frame (count them)
- [ ] Measure the **user's current implementation** on the same workloads. This is the "before" number.

## 3. Phase 2: Candidate data-access designs

Implement each candidate behind the same harness. Keep each one minimal.

| ID | Design | Hypothesis |
|---|---|---|
| A | Current fine-grained `Linker` host calls (baseline) | Slow; dominated by crossings |
| B | Bulk copy: host packs a `#[repr(C)]` staging buffer, `memcpy` into guest memory, one `update` call, `memcpy` back | Big speedup; extra copy is ~N×component size |
| B2 | B, but the host packs directly into guest memory (no host staging buffer) | Saves one copy; same speed |
| C | Compile-time builtin plus unsafe intrinsics: the guest reads and writes the **host staging buffer** in place through an inlined, bounds-checked builtin; scripts are components | No guest copy and near-zero call overhead; needs components |
| C2 | C, but the builtin also does validation at write time (NaN, ranges) and tracks dirty bits | Write-back costs only O(changed) |
| D | C pointing **directly at Bevy table columns** (single archetype, dense) | Likely rejected (layout, change detection, borrow safety). Measure only to quantify what the staging copy costs |
| E | Hybrid: script-only components live entirely in guest memory; engine components use C/C2 | Lowest memory for script state |

For each, record speed, memory, crossings, and the code complexity on both host and guest side.

**Things to check during Phase 2:**
- Whether inlining actually happens (inspect the compiled code or compare benchmarks with `compiler_inlining` on and off).
- Accessing data per field through builtin getters versus handing the guest a typed slice view. Which one LLVM and Cranelift optimize better in loops? Is the bounds check hoisted out of the loop?
- How SoA (struct of arrays: separate position, rotation, scale arrays) compares with AoS (array of structs) staging layout for W1–W3.
- Change detection: whether `set_if_neq` versus dirty bits versus `bypass_change_detection` plus manual `set_changed` changes the cost of downstream systems like transform propagation.

## 4. Phase 3: Runtime configuration sweep

Run with the winning design(s) from Phase 2:

- [ ] `compiler_inlining` on and off (plus the intra-module inlining flag, if exposed)
- [ ] Interruption: epoch versus fuel versus none (for reference only)
- [ ] Allocation: pooling allocator versus on-demand; memory reservation, guard sizes, and copy-on-write memory init. Measure resident memory per instance and instantiation time.
- [ ] Bounds checks: signals-based (guard pages) versus explicit checks
- [ ] Wasm SIMD on and off in the guest SDK (vector math)
- [ ] **Pulley (interpreter)** run of the same workloads. Do compile-time builtins and intrinsics work there? This decides the iOS story.
- [ ] Instance strategy: one instance per script versus shared instances; `InstancePre` reuse; resetting memory on reuse
- [ ] `ResourceLimiter` caps: confirm they cost nothing when not hit

## 5. Phase 4: Bevy-native ergonomics

Make scripts read like Bevy and plug into Bevy's scheduler, while keeping the fast path from Phases 2–3.

- [ ] **Guest SDK crate** (`ugc-sdk`), with target syntax like:
  ```rust
  #[system]
  fn move_enemies(mut q: Query<(&mut Transform, &Velocity), With<Enemy>>, time: Res<Time>) {
      for (mut t, v) in &mut q { t.translation += v.0 * time.delta_secs(); }
  }

  #[derive(Component)] // script-defined component
  struct Health(f32);
  ```
  - A proc macro generates: (a) a metadata export describing each system's params, meaning which components are accessed, read or write, filters, and resources; (b) the entry point that wraps the shared buffers as typed iterators.
  - `Commands` (spawn from approved prefabs/bundles, despawn, insert/remove), `EventWriter`/`EventReader` (or Bevy `Message`s, depending on version), `Local<T>`, `Res<T>` for frame globals.
- [ ] **Host side:** at load time, turn each script system's metadata into a **real Bevy system** with dynamic access, using `QueryBuilder` / `SystemParamBuilder` / `FilteredEntityMut`, or whatever the pinned version offers. Then:
  - Scripts get scheduled, parallelized and ambiguity-checked by Bevy like native systems.
  - Set ordering (`.before`/`.after` sets that creators can target)
  - Disjoint scripts run in parallel (each has its own `Store`, so this works)
- [ ] **Script-defined components:** compare (i) registering them as dynamic Bevy components (`ComponentDescriptor`; visible to inspectors, queries and saving) with (ii) keeping them only in guest memory (design E). Measure memory and speed, and decide per use case. Possibly make it configurable per component.
- [ ] **Entity handles:** generational, validated on every use, scoped to what the script may touch (owned entities or query results). A guest can never forge access to an entity outside its permissions.
- [ ] Ergonomics check: write the 8 workloads in the SDK and compare line count and readability with the native Bevy versions. Aim for nearly identical code.

## 6. Phase 5: Safety gate (required before any design is chosen)

- [ ] Hostile-guest test suite:
  - Out-of-bounds index and pointer via every builtin function; integer-overflow lengths
  - NaN, Inf and denormal values; non-normalized quaternions; huge scales
  - Infinite loop (epoch trap within a frame budget); deep recursion (stack-limit trap)
  - Memory exhaustion (`ResourceLimiter` trips, host survives)
  - Forged or stale `Entity` handles; touching entities owned by another script
  - Spam of structural commands (per-frame caps)
  - Re-entrancy: guest calls the host, which calls back into the guest (should be impossible or rejected)
- [ ] **Fuzz the builtin component** (`cargo-fuzz`, or Wasmtime's fuzzing helpers if any): random call sequences with random arguments, asserting the host never misbehaves.
- [ ] Check that the host pointers in `HostState` are cleared after every call, and that no builtin can reach them outside a call.
- [ ] Add compile-time layout assertions (`offset_of!`, `size_of`, `align_of`) for every struct shared with the builtin.
- [ ] Document the trusted code base: list exactly which code can break the sandbox if it has a bug.

## 7. Phase 6: Decision and integration proposal

- [ ] Weighted decision matrix: speed 35%, memory 25%, ergonomics 30%, portability 10%. Safety is pass/fail.
- [ ] `RESULTS.md` should include tables for every workload and design, charts if helpful, the decision, rejected options with reasons, and known risks (e.g. compile-time builtins maturity, Pulley support).
- [ ] Integration proposal for the real codebase: migration steps, API break list for existing scripts (core module → component, if needed), and a rough effort estimate.
- [ ] **Ask the user before you start changing production code.**

## 8. Expected outcome (hypothesis to prove or disprove, not to assume)

Design **C2 + E**:
- Engine components go through an inlined, bounds-checked compile-time builtin over a host staging buffer, with dirty tracking.
- Script-only state lives in guest memory.
- Each script system becomes a dynamically built Bevy system.
- Epoch interruption, a pooling allocator, and `ResourceLimiter` caps.

Expected: within roughly 1.5–3× of native Bevy on W1–W3, extra memory of about one staging copy of the hot components plus a small per-instance overhead, and script code that is nearly identical to Bevy code. If Pulley doesn't support builtins, the mobile fallback is design B2.

## 9. Deliverables checklist

- [ ] `experiments/scripting-bench/`: harness, workloads, every candidate design
- [ ] `ugc-sdk/`: guest SDK prototype with the `#[system]` macro
- [ ] `ugc-host/`: host plugin prototype (`UgcScriptingPlugin`)
- [ ] `ugc-builtin/`: trusted builtin component, plus its fuzz target
- [ ] `RESULTS.md`: numbers, decision, risks
- [ ] `INTEGRATION.md`: plan for moving the real codebase over
