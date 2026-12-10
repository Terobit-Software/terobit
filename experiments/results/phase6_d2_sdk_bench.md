# Phase 6: D2 (zero-copy builtin) through the SDK

Branch `research/d2-zero-copy`. The same `demo-script` source, built twice:
default (B2) and `--features ugc-sdk/backend-direct` (D2). `sdk_bench 300`,
two runs of each backend alternated in one session, `run_budget_ticks: 200`
(D2's W5 at 100k otherwise passes the default 20-tick deadline on slow
frames and the script is disabled). Columns: whole-frame median and p95 µs,
ratio to native from the same run, then mean µs per run spent setting
descriptors / staging (`pack`), in the guest, and writing back or fixing up.

## B2 (default)

| workload | N | native | script | p95 | ratio | pack | guest | write-back |
|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 14 / 8 | 20 / 24 | 26 / 30 | 1.4× / 3.1× | 4 / 6 | 16 / 18 | 0 / 0 |
| W2 dense integrate | 10000 | 23 / 28 | 84 / 120 | 129 / 181 | 3.7× / 4.4× | 7 / 11 | 27 / 36 | 56 / 77 |
| W3 sparse 1% writes | 10000 | 18 / 14 | 33 / 33 | 53 / 46 | 1.8× / 2.3× | 5 / 5 | 26 / 22 | 7 / 9 |
| W5 B2 (script component) | 10000 | 30 / 30 | 90 / 89 | 170 / 133 | 3.0× / 3.0× | 9 / 9 | 35 / 31 | 59 / 54 |
| W5 E (guest-memory map) | 10000 | 29 / 29 | 117 / 116 | 144 / 194 | 4.0× / 4.0× | 7 / 8 | 59 / 63 | 50 / 55 |
| W1 read-only scan | 100000 | 180 / 259 | 321 / 306 | 385 / 374 | 1.8× / 1.2× | 103 / 98 | 224 / 210 | 0 / 0 |
| W2 dense integrate | 100000 | 350 / 354 | 1087 / 1049 | 1584 / 1667 | 3.1× / 3.0× | 139 / 137 | 324 / 370 | 745 / 726 |
| W3 sparse 1% writes | 100000 | 145 / 245 | 408 / 400 | 445 / 455 | 2.8× / 1.6× | 85 / 77 | 203 / 214 | 115 / 115 |
| W5 B2 (script component) | 100000 | 411 / 398 | 1525 / 1286 | 1866 / 1392 | 3.7× / 3.2× | 190 / 173 | 470 / 395 | 844 / 737 |
| W5 E (guest-memory map) | 100000 | 513 / 464 | 2427 / 1349 | 2678 / 1479 | 4.7× / 2.9× | 175 / 125 | 1137 / 638 | 1113 / 609 |

## D2 (`backend-direct`)

| workload | N | native | script | p95 | ratio | descriptors | guest | fix-up + ticks |
|---|---|---|---|---|---|---|---|---|
| W1 read-only scan | 10000 | 8 / 8 | 229 / 228 | 250 / 262 | 29.9× / 29.7× | 0 / 0 | 227 / 228 | 0 / 0 |
| W2 dense integrate | 10000 | 23 / 25 | 837 / 836 | 989 / 1010 | 36.6× / 33.2× | 0 / 0 | 769 / 777 | 86 / 86 |
| W3 sparse 1% writes | 10000 | 15 / 15 | 519 / 474 | 570 / 784 | 35.0× / 31.8× | 1 / 1 | 501 / 545 | 8 / 8 |
| W5 B2 (script component) | 10000 | 35 / 52 | 980 / 1263 | 1215 / 1571 | 27.6× / 24.4× | 1 / 1 | 919 / 1135 | 92 / 122 |
| W5 E (guest-memory map) | 10000 | 35 / 34 | 1065 / 1069 | 1843 / 1665 | 30.7× / 31.3× | 1 / 1 | 1074 / 1125 | 91 / 96 |
| W1 read-only scan | 100000 | 269 / 267 | 2379 / 2405 | 3377 / 2734 | 8.8× / 9.0× | 1 / 1 | 2679 / 2440 | 0 / 1 |
| W2 dense integrate | 100000 | 365 / 345 | 8696 / 8554 | 14675 / 9076 | 23.8× / 24.8× | 5 / 5 | 8845 / 7686 | 1319 / 1065 |
| W3 sparse 1% writes | 100000 | 197 / 152 | 4637 / 4496 | 5435 / 5993 | 23.5× / 29.6× | 2 / 2 | 4687 / 4604 | 84 / 83 |
| W5 B2 (script component) | 100000 | 434 / 406 | 10071 / 10690 | 16870 / 17032 | 23.2× / 26.4× | 8 / 9 | 10070 / 10730 | 1438 / 1557 |
| W5 E (guest-memory map) | 100000 | 470 / 402 | 11405 / 11136 | 18003 / 16865 | 24.3× / 27.7× | 6 / 6 | 10966 / 10925 | 1409 / 1252 |

## D2 steps (100k, whole-frame median µs, one or two runs each)

| step | W1 | W2 | W3 |
|---|---|---|---|
| one `get-u32` call per word (first working version) | 5271 / 5189 | 11917 / 11827 | 6096 / 6025 |
| + `get-row`: one call reads all 16 words, each word bounds-checked | 3366 / 3287 | 12308 / 11890 | 6052 / 5871 |
| + `get-row` checks bounds once per row, then unchecked loads | 2334 / 2421 | 10034 | 4582 |
| + `get-row` only for components of 6+ words (`Vel` back on `get-u32`) | 2379 / 2405 | 8696 / 8554 | 4637 / 4496 |

## Load cost (`load_cost` example, median of 10)

| | |
|---|---|
| B2 `load_script_systems`, 4 systems (72 KiB) | 28.1 ms |
| D2 `load_script_systems`, same 4 systems (81 KiB) | 87.5 ms |
