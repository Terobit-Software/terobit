### knobs: default
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
| A | 1 | 12964.0 | 191.0 | 128.0 | 18.9 | 24.2 |
| A | 100 | 10.1 | 8.4 | 128.0 | 18.9 | 6.6 |
| A | 1000 | 6.8 | 7.0 | 128.0 | 18.9 | 5.4 |
| B2 | 1 | 3392.0 | 160.1 | 192.0 | 44.3 | 63.4 |
| B2 | 100 | -44.6 | 8.5 | 192.0 | 44.3 | 7.2 |
| B2 | 1000 | 18.4 | 7.0 | 192.0 | 44.3 | 8.4 |
| C | 1 | 5880.0 | 186.3 | 128.0 | 56.0 | 36.7 |
| C | 100 | 13.0 | 12.6 | 128.0 | 56.0 | 5.6 |
| C | 1000 | 10.6 | 11.0 | 128.0 | 56.0 | 8.4 |
| D | 1 | 576.0 | 186.0 | 128.0 | 56.0 | 43.6 |
| D | 100 | 3.4 | 12.3 | 128.0 | 56.0 | 6.0 |
| D | 1000 | 10.5 | 10.7 | 128.0 | 56.0 | 10.4 |

### knobs: nopool
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
| A | 1 | 12568.0 | 53.7 | 128.0 | 18.9 | 20.6 |
| A | 100 | 9.6 | 6.7 | 128.0 | 18.9 | 5.9 |
| A | 1000 | 6.8 | 6.6 | 128.0 | 18.9 | 5.0 |
| B2 | 1 | 3216.0 | 22.8 | 192.0 | 44.3 | 57.3 |
| B2 | 100 | -42.4 | 6.8 | 192.0 | 44.3 | 8.6 |
| B2 | 1000 | 18.0 | 6.6 | 192.0 | 44.3 | 8.8 |
| C | 1 | 5228.0 | 49.0 | 128.0 | 56.0 | 40.0 |
| C | 100 | 19.0 | 10.9 | 128.0 | 56.0 | 5.9 |
| C | 1000 | 10.7 | 10.5 | 128.0 | 56.0 | 8.6 |
| D | 1 | 544.0 | 48.7 | 128.0 | 56.0 | 51.2 |
| D | 100 | 3.4 | 10.6 | 128.0 | 56.0 | 6.8 |
| D | 1000 | 9.7 | 10.3 | 128.0 | 56.0 | 8.1 |

### knobs: nocow
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
| A | 1 | 12572.0 | 190.9 | 128.0 | 16.7 | 23.0 |
| A | 100 | 11.9 | 8.4 | 128.0 | 16.7 | 6.2 |
| A | 1000 | 7.1 | 7.0 | 128.0 | 16.7 | 6.2 |
| B2 | 1 | 3076.0 | 159.9 | 192.0 | 36.7 | 47.6 |
| B2 | 100 | -44.8 | 8.5 | 192.0 | 36.7 | 9.5 |
| B2 | 1000 | 18.7 | 7.0 | 192.0 | 36.7 | 10.8 |
| C | 1 | 5796.0 | 186.2 | 128.0 | 52.2 | 51.4 |
| C | 100 | 11.5 | 12.6 | 128.0 | 52.2 | 5.9 |
| C | 1000 | 10.4 | 11.0 | 128.0 | 52.2 | 7.6 |
| D | 1 | 628.0 | 185.9 | 128.0 | 52.2 | 22.8 |
| D | 100 | 7.6 | 12.3 | 128.0 | 52.2 | 5.9 |
| D | 1000 | 10.3 | 10.7 | 128.0 | 52.2 | 8.9 |

### knobs: nopool,nocow
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
| A | 1 | 12512.0 | 53.6 | 128.0 | 16.7 | 23.8 |
| A | 100 | 8.2 | 6.7 | 128.0 | 16.7 | 6.0 |
| A | 1000 | 6.6 | 6.6 | 128.0 | 16.7 | 6.1 |
| B2 | 1 | 3448.0 | 22.6 | 192.0 | 36.7 | 50.6 |
| B2 | 100 | 28.0 | 6.8 | 192.0 | 36.7 | 10.7 |
| B2 | 1000 | 18.3 | 6.6 | 192.0 | 36.7 | 10.5 |
| C | 1 | 5196.0 | 48.8 | 128.0 | 52.2 | 30.2 |
| C | 100 | 20.6 | 10.9 | 128.0 | 52.2 | 6.6 |
| C | 1000 | 4.8 | 10.5 | 128.0 | 52.2 | 6.8 |
| D | 1 | 560.0 | 48.6 | 128.0 | 52.2 | 34.2 |
| D | 100 | 4.2 | 10.6 | 128.0 | 52.2 | 7.6 |
| D | 1000 | 0.2 | 10.3 | 128.0 | 52.2 | 7.9 |

### knobs: nosignals
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
Error: maximum memory size of 0x4000000 bytes exceeds the configured memory reservation of 0x0 bytes

Stack backtrace:
   0: msg<alloc::string::String>
             at /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/anyhow-1.0.105/src/backtrace.rs:10:14
   1: ext_into_anyhow<alloc::string::String>
             at /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmtime-internal-core-51.0.1/src/error/error.rs:1373:9
   2: into_anyhow<wasmtime_internal_core::error::error::MessageError<alloc::string::String>>
             at /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmtime-internal-core-51.0.1/src/error/vtable.rs:178:17
   3: into_anyhow
             at /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmtime-internal-core-51.0.1/src/error/error.rs:1703:22
   4: from
             at /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wasmtime-internal-core-51.0.1/src/error/error.rs:543:17
   5: from_residual<wasmtime::engine::Engine, wasmtime_internal_core::error::error::Error, anyhow::Error>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/result.rs:2189:27
   6: engine
   7: new
             at ./scripting-bench/src/bench.rs:702:24
   8: make_runner
             at ./scripting-bench/src/bench.rs:1572:21
   9: mode_mem
             at ./scripting-bench/src/main.rs:254:33
  10: main
             at ./scripting-bench/src/main.rs:277:18
  11: call_once<fn() -> core::result::Result<(), anyhow::Error>, ()>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:250:5
  12: __rust_begin_short_backtrace<fn() -> core::result::Result<(), anyhow::Error>, core::result::Result<(), anyhow::Error>>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/sys/backtrace.rs:166:18
  13: {closure#0}<core::result::Result<(), anyhow::Error>>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/rt.rs:206:18
  14: <&dyn core::ops::function::Fn<(), Output = i32> + core::marker::Sync + core::panic::unwind_safe::RefUnwindSafe as core::ops::function::FnOnce<()>>::call_once
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:287:21
  15: std::panicking::catch_unwind::do_call::<&dyn core::ops::function::Fn<(), Output = i32> + core::marker::Sync + core::panic::unwind_safe::RefUnwindSafe, i32>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panicking.rs:581:40
  16: std::panicking::catch_unwind::<i32, &dyn core::ops::function::Fn<(), Output = i32> + core::marker::Sync + core::panic::unwind_safe::RefUnwindSafe>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panicking.rs:544:19
  17: std::panic::catch_unwind::<&dyn core::ops::function::Fn<(), Output = i32> + core::marker::Sync + core::panic::unwind_safe::RefUnwindSafe, i32>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panic.rs:359:14
  18: std::rt::lang_start_internal::{closure#0}
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/rt.rs:175:24
  19: std::panicking::catch_unwind::do_call::<std::rt::lang_start_internal::{closure#0}, isize>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panicking.rs:581:40
  20: std::panicking::catch_unwind::<isize, std::rt::lang_start_internal::{closure#0}>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panicking.rs:544:19
  21: std::panic::catch_unwind::<std::rt::lang_start_internal::{closure#0}, isize>
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/panic.rs:359:14
  22: std::rt::lang_start_internal
             at /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/rt.rs:171:5
  23: main
  24: __libc_start_call_main
             at ./csu/../sysdeps/nptl/libc_start_call_main.h:58:16
  25: __libc_start_main_impl
             at ./csu/../csu/libc-start.c:360:3
  26: _start

### knobs: pulley
| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |
|---|---|---|---|---|---|---|
| A | 1 | 12676.0 | 704.4 | 128.0 | 66.9 | 60.8 |
| A | 100 | 16.7 | 521.5 | 128.0 | 66.9 | 9.0 |
| A | 1000 | 12.0 | 520.1 | 128.0 | 66.9 | 9.0 |
| B2 | 1 | 3456.0 | 673.5 | 192.0 | 132.2 | 89.0 |
| B2 | 100 | 82.6 | 521.5 | 192.0 | 132.2 | 9.9 |
| B2 | 1000 | 83.5 | 520.1 | 192.0 | 132.2 | 14.3 |
| C | 1 | 6252.0 | 699.7 | 128.0 | 71.9 | 23.7 |
| C | 100 | 15.0 | 525.6 | 128.0 | 71.9 | 5.6 |
| C | 1000 | 14.6 | 524.0 | 128.0 | 71.9 | 8.5 |
| D | 1 | 88.0 | 699.4 | 128.0 | 71.9 | 19.6 |
| D | 100 | 6.4 | 525.4 | 128.0 | 71.9 | 5.7 |
| D | 1000 | 8.8 | 523.8 | 128.0 | 71.9 | 8.6 |

