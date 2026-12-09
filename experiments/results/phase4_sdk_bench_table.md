Per-entity (`table_staging: false`) vs per-table staging (default). Median of 3 interleaved runs of `sdk_bench 200`; native is the median over all 6. Phase columns are mean µs per run on the per-table path.

| workload | N | native µs | per-entity µs | per-table µs | per-entity × | per-table × | collect | pack | guest | write-back |
|---|---|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 8 | 149 | 151 | 18.6× | 18.9× | 69 | 64 | 18 | 0 |
| W2 dense integrate | 10000 | 23 | 428 | 244 | 18.6× | 10.6× | 63 | 66 | 35 | 106 |
| W3 sparse 1% writes | 10000 | 15 | 181 | 118 | 12.1× | 7.9× | 49 | 46 | 22 | 6 |
| W5 B2 (script component) | 10000 | 26 | 582 | 270 | 22.4× | 10.4× | 51 | 57 | 40 | 125 |
| W5 E (guest-memory map) | 10000 | 33 | 510 | 271 | 15.5× | 8.2× | 56 | 64 | 132 | 91 |
| W1 read-only scan | 100000 | 215 | 1450 | 1408 | 6.7× | 6.5× | 581 | 657 | 220 | 1 |
| W2 dense integrate | 100000 | 353 | 4495 | 2502 | 12.7× | 7.1× | 529 | 739 | 332 | 926 |
| W3 sparse 1% writes | 100000 | 145 | 2297 | 1503 | 15.8× | 10.4× | 572 | 673 | 218 | 91 |
| W5 B2 (script component) | 100000 | 428 | 5930 | 3189 | 13.8× | 7.4× | 581 | 808 | 490 | 1426 |
| W5 E (guest-memory map) | 100000 | 408 | 6552 | 5033 | 16.1× | 12.4× | 596 | 813 | 3098 | 1030 |
