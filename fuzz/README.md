# Fuzzing

cargo-fuzz (libFuzzer) targets for the `.tbpk` reader in `runtime_assets`. This
crate is excluded from the workspace: it builds on nightly with fuzzer
instrumentation.

The harnesses live in `runtime_assets::fuzz` (`readers/fuzz.rs`, behind the
`fuzzing` feature), so the same inputs also replay on stable in nextest.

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
