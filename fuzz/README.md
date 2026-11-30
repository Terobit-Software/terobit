# Sandbox fuzzing

cargo-fuzz (libFuzzer) targets for `runtime_sandbox`. This crate is excluded
from the workspace: it builds on nightly with fuzzer instrumentation.

## `sandbox_paths`

A differential fuzzer for the module command, DIRECT and MIRROR paths. The
harness lives in `runtime_sandbox::fuzz` (behind the `fuzzing` feature), so
the same inputs also run on stable in nextest. Each input, built with
`arbitrary`, is a world of entities (the module's, the host's and another
module's), a query, and up to 6 stages of module operations: command buffers
(valid, raw and torn), flushes, DIRECT `set`, `set_range` and reads, MIRROR
writes with dirty bits, raw DIRECT calls, host changes between stages, and
garbage written into the handle pool, the mirror and the notice and status
pointers.

It runs every input on two sides at once, one writing through DIRECT and one
through MIRROR, next to a small model of what every entity should hold, and
after every flush and stage checks that the sides and the model agree on
components, handle tables, statuses and write outcomes, that no entity the
module doesn't own changed, and that nothing is left bound after a stage.

## Running

```bash
cargo install cargo-fuzz
rustup component add llvm-tools-preview --toolchain nightly   # for coverage
cd fuzz
cargo +nightly fuzz run -s none sandbox_paths -- -max_len=8192 -len_control=0
```

`-s none`: AddressSanitizer breaks Bevy's link on macOS (`initializer pointer
has no target`), and the harness is safe Rust, so bounds are checked anyway.
Add `-fork=8 -ignore_crashes=1` to use more cores and keep going past
crashes.

Crashes land in `artifacts/sandbox_paths/`. Minimise one with
`cargo +nightly fuzz tmin -s none sandbox_paths <crash>`, then copy it into
`regressions/` with a name that says what it found; `cargo nextest run -p
runtime_sandbox fuzz` replays every file there.

Coverage:

```bash
cargo +nightly fuzz coverage -s none sandbox_paths
```

## Regressions

| file | what it found |
|------|---------------|
| `light_requires_transform` | adding a `DirectionalLight` (or `Camera`) gives the entity an identity `Transform`, a Bevy required component. Expected, but undocumented; now documented in the ABI, and in the model |
| `scribbled_mirror_len_overflow` | harness bug: the test guest's helpers trusted the `len` and pointers in a mirror header the module had scribbled on, and overflowed. The host was never at fault; the helpers now clamp and saturate |
| `scribbled_mirror_len_oom` | the same harness bug, reached as an out-of-memory: a scribbled `len` of billions of rows made the helper allocate before it overflowed |
