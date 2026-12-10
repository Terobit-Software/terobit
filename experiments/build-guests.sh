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
# SDK scripts used by ugc-host's tests and benchmark.
mkdir -p ../ugc-host/tests/wasm
cargo build -q --release --target wasm32-unknown-unknown -p demo-script -p hostile-sdk
cp target/wasm32-unknown-unknown/release/{demo_script,hostile_sdk}.wasm ../ugc-host/tests/wasm/
# The same demo script built for the zero-copy D2 path (imports ugc:ecs/data).
cargo build -q --release --target wasm32-unknown-unknown -p demo-script -p hostile-sdk --features ugc-sdk/backend-direct --target-dir target-direct
cp target-direct/wasm32-unknown-unknown/release/demo_script.wasm ../ugc-host/tests/wasm/demo_script_direct.wasm
cp target-direct/wasm32-unknown-unknown/release/hostile_sdk.wasm ../ugc-host/tests/wasm/hostile_sdk_direct.wasm
ls -l ../scripting-bench/*.wasm ../ugc-host/tests/wasm/*.wasm
