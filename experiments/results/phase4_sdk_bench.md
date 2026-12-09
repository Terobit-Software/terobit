| workload | N | native median µs | script median µs | script p95 µs | ratio (median) | collect | pack | guest | write-back | cmds (mean µs/run) |
|---|---|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 8 | 151 | 197 | 19.6x | 35 | 108 | 16 | 0 | 0 |
| W2 dense integrate | 10000 | 23 | 454 | 542 | 19.9x | 36 | 173 | 31 | 217 | 0 |
| W3 sparse 1% writes | 10000 | 15 | 161 | 259 | 10.8x | 27 | 89 | 17 | 39 | 0 |
| W5 B2 (script component) | 10000 | 24 | 582 | 713 | 24.0x | 34 | 216 | 42 | 299 | 0 |
| W5 E (guest-memory map) | 10000 | 30 | 466 | 552 | 15.6x | 31 | 147 | 89 | 182 | 0 |
| W1 read-only scan | 100000 | 172 | 1833 | 2082 | 10.6x | 411 | 1233 | 223 | 1 | 0 |
| W2 dense integrate | 100000 | 316 | 3684 | 4570 | 11.7x | 352 | 1514 | 309 | 1826 | 0 |
| W3 sparse 1% writes | 100000 | 122 | 2023 | 2545 | 16.6x | 346 | 1051 | 178 | 532 | 0 |
| W5 B2 (script component) | 100000 | 433 | 6166 | 6886 | 14.2x | 400 | 2246 | 481 | 3095 | 0 |
| W5 E (guest-memory map) | 100000 | 415 | 6624 | 7477 | 15.9x | 374 | 1604 | 2473 | 1991 | 0 |
