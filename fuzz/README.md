# Fuzzing

cargo-fuzz (libFuzzer) targets for `runtime_sandbox` and the `.tbpk` reader in
`runtime_assets`. This crate is excluded from the workspace: it builds on
nightly with fuzzer instrumentation.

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
`regressions/sandbox_paths/` with a name that says what it found; `cargo nextest run -p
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

# Pack reader fuzzing

Three targets for the `.tbpk` reader. The harnesses live in
`runtime_assets::fuzz` (`readers/fuzz.rs`, behind the `fuzzing` feature), so
the same inputs also replay on stable in nextest.

| target          | input                                                                  |
|-----------------|------------------------------------------------------------------------|
| `pack_open`     | arbitrary bytes as a whole `.tbpk`, opened and, if it opens, read in full |
| `pack_read`     | a valid built pack (basic1 at the smallest, default and largest chunk size, signed and unsigned, the rich test pack, and the golden packs), structurally edited: manifest, index and chunk fields, chunk bytes (rehashed or real zstd), signature, header and toc, with the index hash and signature optionally repaired so edits reach the deep checks. Then opened and every file and some ranges read |
| `pack_sections` | raw bytes into one decoder: common header, table of contents, `.tbman`, manifest body, index body (checked against a real manifest), `.tbsig` |

Every pack is opened under all four configs (`allow_unsigned` and trusting the
dev root, each on and off). Besides "never panic, never hang", the harness
asserts:

- loosening the config never turns an open into a failure, a signed pack opens
  the same whatever `allow_unsigned` says, and an unsigned pack never opens
  without it
- a file that reads is exactly its manifest size
- an independent oracle re-reads every chunk straight from the input, hashes
  and decompresses it: a read succeeds only if every chunk it touches verified,
  its bytes are exactly the oracle's, and a read whose chunks all verify must
  succeed. Every file is read twice, so cached chunks are checked too
- every decoded section body re-encodes to exactly its bytes
- no single allocation in a run passes 24 MiB (`fuzz_targets/alloc_cap.rs`).
  `-malloc_limit_mb` only works with a sanitizer's malloc hooks, and these
  targets run with `-s none`, so the cap is a tracking global allocator instead

## Running

Write the seed corpora first (built packs and their sections), then fuzz:

```bash
cargo nextest run --cargo-profile ci -p runtime_assets --features fuzzing --run-ignored only write_fuzz_seeds
cd fuzz
cargo +nightly fuzz run -s none pack_open -- -max_len=16384 -rss_limit_mb=2048 -timeout=10
cargo +nightly fuzz run -s none pack_read -- -rss_limit_mb=2048 -timeout=10
cargo +nightly fuzz run -s none pack_sections -- -max_len=16384 -rss_limit_mb=2048 -timeout=10
```

`-timeout=10` catches hangs. Add `-fork=3 -ignore_crashes=1 -max_total_time=2400`
to run longer on more cores. `pack_read` is slow (~150 runs/s per core)
because it reads multi-MB packs in full every time it opens one.

Crashes land in `artifacts/<target>/`. Minimise with `cargo +nightly fuzz tmin
-s none <target> <crash>`, copy it to `regressions/<target>/` with a name that
says what it found, and add a test in `runtime_assets/src/readers/archive_tests.rs`
for the bug itself. `cargo nextest run -p runtime_assets --features fuzzing fuzz`
replays every file in `regressions/pack_*`.

Coverage:

```bash
cargo +nightly fuzz coverage -s none pack_open
```

## Last run

2026-11-30, 40 minutes each, all three at once with `-fork=3` on an M-series Mac,
with the 24 MiB allocation cap: no crashes, ooms or timeouts.

| target          | runs       | edges | corpus |
|-----------------|------------|-------|--------|
| `pack_open`     | 14,267,883 | 1,093 | 388    |
| `pack_sections` | 12,277,676 | 2,052 | 911    |
| `pack_read`     | 1,046,461  | 2,442 | 822    |

## Pack regressions

| file | what it found |
|------|---------------|
| `pack_sections/overlong_varint_index` | postcard accepts overlong varints (`f2 ff ff 00` for `f2 ff 7f`), so one index or manifest had many encodings. Bodies must now be their canonical encoding (`PackReadError::NonCanonical`) |
| `pack_open/claimed_1gib_file_reserved_upfront` | a 2.7 KB pack claiming a 1 GiB file made `read_range` reserve 1 GiB before verifying any chunk. Found by hand while checking the allocation cap (the first runs used `-malloc_limit_mb`, which `-s none` ignores). The output now grows only as chunks verify |
