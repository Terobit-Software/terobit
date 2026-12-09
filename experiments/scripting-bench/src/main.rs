//! Scripting benchmark harness. See /PLAN.md and /RESULTS.md.
//!
//! Usage examples:
//!   bench --w W1,W2 --d native,A,B2,C,D --n 1000,10000,100000
//!   bench --w W7 --scripts 1000 --n 10000
//!   bench --mode mem --d A,B2,C,D --scripts 1000
//!   bench --knobs inl=no,int=fuel,pulley
#![allow(clippy::too_many_lines)]

mod bench;
mod builtin;
mod wasm;

use anyhow::{Result, anyhow};
use bench::{Design, W};
use bevy_ecs::prelude::*;
use bevy_transform::components::Transform;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;
use wasm::{Interrupt, Knobs};

/// Counting allocator: live host heap bytes.
struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

fn rss_kb() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn parse_w(s: &str) -> Option<W> {
    Some(match s {
        "W1" => W::W1,
        "W2" => W::W2,
        "W3" => W::W3,
        "W4" => W::W4,
        "W5" => W::W5,
        "W6" => W::W6,
        "W7" => W::W7,
        "W8" => W::W8,
        _ => return None,
    })
}

fn parse_knobs(s: &str) -> Result<Knobs> {
    let mut k = Knobs::default();
    for p in s.split(',').filter(|p| !p.is_empty()) {
        match p {
            "inl=yes" => k.inlining = wasmtime::Inlining::Yes,
            "inl=no" => k.inlining = wasmtime::Inlining::No,
            "inl=intrinsics" => k.inlining = wasmtime::Inlining::Intrinsics,
            "inl=inter" => k.inlining = wasmtime::Inlining::InterModule,
            "int=none" => k.interrupt = Interrupt::None,
            "int=epoch" => k.interrupt = Interrupt::Epoch,
            "int=fuel" => k.interrupt = Interrupt::Fuel,
            "pool" => k.pooling = true,
            "nopool" => k.pooling = false,
            "pulley" => k.pulley = true,
            "nosignals" => k.signals = false,
            "nocow" => k.cow = false,
            "slowpack" => k.fastpack = false,
            "dynlayout" => k.fixed_layout = false,
            "typed" => k.typed = true,
            "simd" => k.simd = true,
            "nolimiter" => k.limiter = false,
            "smallstack" => k.small_stack = true,
            _ => return Err(anyhow!("unknown knob {p}")),
        }
    }
    Ok(k)
}

struct Args {
    ws: Vec<W>,
    ds: Vec<Design>,
    ns: Vec<usize>,
    scripts: Vec<usize>,
    frames: usize,
    warmup: usize,
    knobs: Knobs,
    mode: String,
}

fn args() -> Result<Args> {
    let mut a = Args {
        ws: vec![W::W1, W::W2, W::W3, W::W4, W::W5, W::W6],
        ds: ["native", "A", "B", "B2", "C", "C2", "D", "D2"].iter().filter_map(|s| Design::parse(s)).collect(),
        ns: vec![1000, 10_000, 100_000],
        scripts: vec![1],
        frames: 0,
        warmup: 0,
        knobs: Knobs::default(),
        mode: "time".into(),
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < v.len() {
        let val = v.get(i + 1).cloned().unwrap_or_default();
        match v[i].as_str() {
            "--w" => a.ws = val.split(',').filter_map(parse_w).collect(),
            "--d" => a.ds = val.split(',').filter_map(Design::parse).collect(),
            "--n" => a.ns = val.split(',').filter_map(|x| x.parse().ok()).collect(),
            "--scripts" => a.scripts = val.split(',').filter_map(|x| x.parse().ok()).collect(),
            "--frames" => a.frames = val.parse()?,
            "--warmup" => a.warmup = val.parse()?,
            "--knobs" => a.knobs = parse_knobs(&val)?,
            "--mode" => a.mode = val,
            x => return Err(anyhow!("unknown arg {x}")),
        }
        i += 2;
    }
    Ok(a)
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        return 0.0;
    }
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// Checksum of all translations (to show designs compute the same thing).
fn checksum(world: &mut World) -> f64 {
    world.query::<&Transform>().iter(world).map(|t| f64::from(t.translation.x + t.translation.y + t.translation.z)).sum()
}

struct Row {
    median: f64,
    p95: f64,
}

fn run_one(w: W, d: Design, n: usize, scripts: usize, a: &Args) -> Result<(Row, String)> {
    let n_eff = if w == W::W7 { scripts * 10 } else { n };
    let mut world = bench::make_world(w, d, n_eff);
    let heap0 = LIVE.load(Ordering::Relaxed);
    let (mut r, mut cold) = bench::make_runner(&mut world, w, d, scripts, &a.knobs)?;
    let heap_runner = LIVE.load(Ordering::Relaxed) - heap0;
    let frames = if a.frames > 0 { a.frames } else if n_eff >= 100_000 { 60 } else { 300 };
    let warmup = if a.warmup > 0 { a.warmup } else { 20 };
    let mut changed_q = world.query_filtered::<&Transform, Changed<Transform>>();
    let mut times = Vec::with_capacity(frames);
    let mut down = Vec::with_capacity(frames);
    let mut changed = 0usize;
    let mut calls = Vec::with_capacity(frames);
    for f in 0..(warmup + frames) {
        let t = Instant::now();
        r.frame(&mut world, f as u32)?;
        let dt = t.elapsed();
        if f == 0 {
            cold.first_frame = dt;
        }
        let t = Instant::now();
        let c = bench::changed_count(&mut world, &mut changed_q);
        let ddt = t.elapsed();
        world.clear_trackers();
        if f >= warmup {
            times.push(dt.as_secs_f64() * 1e6);
            calls.push(r.call_time().as_secs_f64() * 1e6);
            down.push(ddt.as_secs_f64() * 1e6);
            changed += c;
        }
    }
    let m = r.mem();
    let median = pct(&mut times, 0.5);
    let p95 = pct(&mut times, 0.95);
    let downm = pct(&mut down, 0.5);
    let callm = pct(&mut calls, 0.5);
    let sum = checksum(&mut world);
    let line = format!(
        "{w:?} | {n_eff} | {scripts} | {d:?} | {median:.1} | {p95:.1} | {{ratio}} | {callm:.1} | {} | {} | {downm:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {:.1} | {:.1} | {sum:.6e}",
        r.crossings(),
        changed / frames,
        m.guest_linear as f64 / 1024.0,
        m.host_staging as f64 / 1024.0,
        m.code as f64 / 1024.0,
        cold.compile.as_secs_f64() * 1e3,
        cold.instantiate_per.as_secs_f64() * 1e6,
        cold.first_frame.as_secs_f64() * 1e6,
        heap_runner as f64 / 1024.0,
    );
    Ok((Row { median, p95 }, line))
}

fn mode_time(a: &Args) -> Result<()> {
    println!("knobs: {}", a.knobs.label());
    println!(
        "| W | N | scripts | design | median µs | p95 µs | × native | in-guest µs | crossings/frame | changed/frame | downstream µs | guest linear KiB | host staging KiB | code KiB | compile ms | inst µs/instance | first frame µs | runner heap KiB | checksum |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for &w in &a.ws {
        let ns: Vec<usize> = if matches!(w, W::W7 | W::W8) { vec![0] } else { a.ns.clone() };
        for &n in &ns {
            for &s in &a.scripts {
                let mut native = None;
                for &d in &a.ds {
                    if d == Design::E && w != W::W5 {
                        continue;
                    }
                    match run_one(w, d, n, s, a) {
                        Ok((row, line)) => {
                            if d == Design::Native {
                                native = Some(row.median);
                            }
                            let ratio = native.map_or("-".to_string(), |b| format!("{:.2}", row.median / b.max(1e-3)));
                            let _ = row.p95;
                            println!("| {} |", line.replace("{ratio}", &ratio));
                        }
                        Err(e) => println!("| {w:?} | {n} | {s} | {d:?} | ERROR: {e:#} |"),
                    }
                }
            }
        }
    }
    Ok(())
}

/// Per-instance memory: instantiate `scripts` instances of the W2 guest and
/// report RSS / heap / linear memory per instance.
fn mode_mem(a: &Args) -> Result<()> {
    println!("knobs: {}", a.knobs.label());
    println!("| design | instances | RSS Δ KiB/instance | host heap Δ KiB/instance | guest linear KiB/instance | code KiB | inst µs/instance |");
    println!("|---|---|---|---|---|---|---|");
    for &d in &a.ds {
        if d == Design::Native {
            continue;
        }
        for &s in &a.scripts {
            let mut world = bench::make_world(W::W7, d, s * 10);
            let rss0 = rss_kb();
            let heap0 = LIVE.load(Ordering::Relaxed);
            let (mut r, cold) = bench::make_runner(&mut world, W::W7, d, s, &a.knobs)?;
            r.frame(&mut world, 0)?;
            let rss1 = rss_kb();
            let heap1 = LIVE.load(Ordering::Relaxed);
            let m = r.mem();
            println!(
                "| {d:?} | {s} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
                (rss1 as f64 - rss0 as f64) / s as f64,
                (heap1 - heap0) as f64 / 1024.0 / s as f64,
                m.guest_linear as f64 / 1024.0 / s as f64,
                m.code as f64 / 1024.0,
                cold.instantiate_per.as_secs_f64() * 1e6,
            );
            drop(r);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let a = args()?;
    match a.mode.as_str() {
        "time" => mode_time(&a),
        "mem" => mode_mem(&a),
        m => Err(anyhow!("unknown mode {m}")),
    }
}
