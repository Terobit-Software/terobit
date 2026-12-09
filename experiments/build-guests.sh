#!/usr/bin/env bash
# Build the benchmark guests and copy them where the harness embeds them.
set -euo pipefail
cd "$(dirname "$0")/guests"
for f in calls mem; do
  cargo build -q --release --target wasm32-unknown-unknown -p bench-guest --features "$f"
  cp target/wasm32-unknown-unknown/release/bench_guest.wasm "../scripting-bench/guest_$f.wasm"
done
# SIMD variant of the mem guest (Phase 3 sweep).
RUSTFLAGS="-C link-arg=-zstack-size=65536 -C target-feature=+simd128" \
  cargo build -q --release --target wasm32-unknown-unknown -p bench-guest --features mem --target-dir target-simd
cp target-simd/wasm32-unknown-unknown/release/bench_guest.wasm ../scripting-bench/guest_mem_simd.wasm
ls -l ../scripting-bench/*.wasm
