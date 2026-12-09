#!/usr/bin/env bash
# Phase 3 runtime configuration sweep. Writes results/phase3_*.md.
set -u
cd "$(dirname "$0")"
B=./target/release/scripting-bench
o=results/phase3_sweep.md
: > $o
run() { echo "### knobs: $1 — $2" >> $o; $B --knobs "$1" $2 2>&1 | grep -v "^knobs" >> $o; echo >> $o; }
for k in "inl=yes" "inl=intrinsics" "inl=no"; do run "$k" "--w W2 --d native,B2,C,D --n 10000"; done
for k in "int=epoch" "int=fuel" "int=none"; do run "$k" "--w W2,W8 --d native,A,B2,D --n 10000 --scripts 1"; done
for k in "int=epoch" "int=fuel" "int=none"; do run "$k" "--w W8 --d native,A,B2,D --scripts 1000"; done
for k in "" "nosignals"; do run "$k" "--w W2,W4 --d native,A,B2,D --n 10000,100000"; done
for k in "" "typed" "simd" "typed,simd"; do run "$k" "--w W2 --d native,B2 --n 10000,100000"; done
for k in "" "nolimiter"; do run "$k" "--w W2,W8 --d native,B2,D --n 10000 --scripts 1"; done
for k in "pulley" "pulley,int=none"; do run "$k" "--w W1,W2,W5 --d native,A,B2,C,D --n 10000"; done
run "pulley" "--w W8 --d native,A,B2,D --scripts 100"
# memory per instance
m=results/phase3_mem.md
: > $m
for k in "" "nopool" "nocow" "nopool,nocow" "nosignals" "pulley"; do
  echo "### knobs: ${k:-default}" >> $m
  $B --mode mem --knobs "$k" --d A,B2,C,D --scripts 1,100,1000 2>&1 | grep -v "^knobs" >> $m
  echo >> $m
done
echo sweep done
