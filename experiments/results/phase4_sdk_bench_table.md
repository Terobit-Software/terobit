Three staging paths. Median of 3 interleaved runs of `sdk_bench 200` each; native is the median over all runs of that session. Phase columns are mean µs per run on the current path.

| workload | N | native µs | per-entity | per-table v1 (previous commit) | per-table v2 (current) | v2 µs | collect | pack | guest | write-back |
|---|---|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 8 | 28.0× | 18.9× | **5.5×** | 44 | 2 | 25 | 17 | 0 |
| W2 dense integrate | 10000 | 30 | 13.8× | 10.6× | **4.0×** | 121 | 3 | 29 | 30 | 66 |
| W3 sparse 1% writes | 10000 | 16 | 13.6× | 7.9× | **3.4×** | 55 | 3 | 23 | 26 | 6 |
| W5 B2 (script component) | 10000 | 39 | 16.4× | 10.4× | **4.5×** | 174 | 2 | 27 | 42 | 105 |
| W5 E (guest-memory map) | 10000 | 38 | 13.3× | 8.2× | **4.8×** | 180 | 3 | 27 | 91 | 62 |
| W1 read-only scan | 100000 | 162 | 10.6× | 6.5× | **3.9×** | 641 | 60 | 412 | 196 | 0 |
| W2 dense integrate | 100000 | 324 | 14.5× | 7.1× | **5.1×** | 1639 | 59 | 495 | 355 | 835 |
| W3 sparse 1% writes | 100000 | 162 | 13.9× | 10.4× | **4.5×** | 734 | 58 | 390 | 253 | 66 |
| W5 B2 (script component) | 100000 | 431 | 14.4× | 7.4× | **4.8×** | 2050 | 57 | 526 | 488 | 1164 |
| W5 E (guest-memory map) | 100000 | 432 | 13.8× | 12.4× | **7.0×** | 3010 | 60 | 496 | 1865 | 689 |

## Dense `EntityMap`

`EntityMap` changed from a hash map to a dense array with a generation check. Three runs of `sdk_bench 200`, W5 E only; the medians are in bold.

| N | native µs (3 runs) | script µs | ratio | guest µs | hash-map ratio | hash-map guest µs |
|---|---|---|---|---|---|---|
| 10000 | 38 / 37 / 39 | 150 / 132 / 230 | 3.9× / 3.6× / 5.9× → **3.9×** | 56 / 50 / 76 → **56** | 4.8× | 91 |
| 100000 | 419 / 407 / 419 | 1768 / 2526 / 1663 | 4.2× / 6.2× / 4.0× → **4.2×** | 656 / 785 / 519 → **656** | 7.0× | 1865 |

## Delta staging, branchless validation, hoisted guest fetch

Before = the previous commit (dense `EntityMap`), after = this one. Both binaries ran in the same session, alternating, 6 runs of `sdk_bench 200` each. Ratios are medians over the 6 runs, and native is the median over all 12. Phase columns are mean µs per run, median over the runs.

| workload | N | native µs | before µs | after µs | before | **after** | after, range of 6 | pack µs | guest µs | write-back µs |
|---|---|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 8 | 38 | 20 | 4.8× | **2.6×** | 1.5–2.9× | 22 → 4 | 16 → 16 | 0 → 0 |
| W2 dense integrate | 10000 | 23 | 122 | 86 | 5.3× | **3.8×** | 3.7–4.7× | 30 → 8 | 30 → 28 | 67 → 54 |
| W3 sparse 1% writes | 10000 | 15 | 50 | 34 | 3.3× | **2.2×** | 1.7–3.4× | 24 → 5 | 22 → 22 | 6 → 8 |
| W5 B2 (script component) | 10000 | 30 | 159 | 94 | 5.3× | **3.1×** | 2.2–4.7× | 32 → 10 | 40 → 34 | 90 → 56 |
| W5 E (guest-memory map) | 10000 | 30 | 147 | 126 | 4.9× | **4.2×** | 3.5–5.9× | 30 → 9 | 57 → 66 | 64 → 56 |
| W1 read-only scan | 100000 | 208 | 727 | 308 | 3.5× | **1.5×** | 1.3–1.9× | 474 → 105 | 240 → 214 | 1 → 0 |
| W2 dense integrate | 100000 | 354 | 1661 | 1076 | 4.7× | **3.0×** | 2.8–3.9× | 559 → 146 | 348 → 320 | 743 → 714 |
| W3 sparse 1% writes | 100000 | 157 | 836 | 444 | 5.3× | **2.8×** | 2.4–3.6× | 476 → 96 | 223 → 236 | 88 → 122 |
| W5 B2 (script component) | 100000 | 428 | 2449 | 1362 | 5.7× | **3.2×** | 2.5–3.8× | 660 → 182 | 603 → 438 | 1246 → 794 |
| W5 E (guest-memory map) | 100000 | 416 | 1976 | 1440 | 4.8× | **3.5×** | 3.3–4.6× | 587 → 148 | 622 → 748 | 759 → 706 |

What changed:
- **Delta staging** (`UgcConfig::delta_staging`, on by default). Each query's staging buffers survive between runs. Pack copies only rows whose change tick moved since the last staging, or whose entity changed; the script's own accepted writes are already in the guest.
- **Branchless `Transform` validation**: one integer compare per float covers both finiteness and bounds.
- **Hoisted column pointers in the SDK**: `QueryData::state` resolves them once per query instead of once per row.
- **Bulk copies for script-component write-back.**

Where the time goes after (at 100k entities):
- Pack is now mostly reading the entity and change-tick arrays from DRAM.
- Write-back is bound by memory traffic: a 4.8 MB `memcpy` alone takes ~300 µs on this VM.
- The W5 E guest is slower than before: its staging buffers are no longer hot in cache when it runs, because pack no longer rewrites them.
