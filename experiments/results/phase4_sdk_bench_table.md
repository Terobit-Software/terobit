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
