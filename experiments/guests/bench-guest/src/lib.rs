//! Benchmark guest. One source, two builds:
//! - `calls`: every field access is an import (`ugc:ecs/data`).
//! - `mem`: the host stages columns into this module's linear memory.
//!
//! The workload code is shared through the `Data` trait so both builds run
//! the same arithmetic.
#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;
#[cfg(feature = "mem")]
use alloc::vec::Vec;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

// A tiny bump allocator would leak across frames; use a simple global
// allocator built on `memory.grow` via the `dlmalloc`-free approach: we only
// allocate a handful of long-lived Vecs, so a bump allocator is fine.
mod bump {
    use core::alloc::{GlobalAlloc, Layout};
    use core::cell::UnsafeCell;
    pub struct Bump(UnsafeCell<usize>);
    unsafe impl Sync for Bump {}
    impl Bump {
        pub const fn new() -> Self {
            Self(UnsafeCell::new(0))
        }
    }
    unsafe impl GlobalAlloc for Bump {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let top = unsafe { &mut *self.0.get() };
            if *top == 0 {
                *top = core::arch::wasm32::memory_size(0) * 65536;
            }
            let start = (*top + l.align() - 1) & !(l.align() - 1);
            let end = start + l.size();
            let have = core::arch::wasm32::memory_size(0) * 65536;
            if end > have {
                let pages = (end - have).div_ceil(65536);
                if core::arch::wasm32::memory_grow(0, pages) == usize::MAX {
                    return core::ptr::null_mut();
                }
            }
            *top = end;
            start as *mut u8
        }
        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
        unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
            // In-place growth isn't tracked; copy. Only used for growing buffers.
            let n = unsafe { self.alloc(Layout::from_size_align_unchecked(new, l.align())) };
            if !n.is_null() {
                unsafe { core::ptr::copy_nonoverlapping(p, n, l.size().min(new)) };
            }
            n
        }
    }
}
#[global_allocator]
static ALLOC: bump::Bump = bump::Bump::new();

pub const POS: u32 = 0;
pub const VEL: u32 = 1;
pub const HEALTH: u32 = 2;
pub const TARGET: u32 = 3;

/// Field access, implemented either by imports or by linear memory.
trait Data {
    fn rows(c: u32) -> u32;
    fn get(c: u32, r: u32, f: u32) -> f32;
    fn set(c: u32, r: u32, f: u32, v: f32);
    fn get_u(c: u32, r: u32, f: u32) -> u32;
    fn cmd(op: u32, a: u32, x: f32, y: f32, z: f32);
}

#[inline(always)]
fn k1<D: Data>() -> f32 {
    let n = D::rows(POS);
    let mut s = 0.0;
    for r in 0..n {
        s += D::get(POS, r, 0) + D::get(POS, r, 1) + D::get(POS, r, 2);
    }
    s
}

#[inline(always)]
fn k2<D: Data>(dt: f32) {
    let n = D::rows(POS);
    for r in 0..n {
        for f in 0..3 {
            D::set(POS, r, f, D::get(POS, r, f) + D::get(VEL, r, f) * dt);
        }
    }
}

#[inline(always)]
fn k3<D: Data>(dt: f32, frame: u32) {
    // Read every entity, write ~1% of them.
    let n = D::rows(POS);
    let k = frame % 100;
    for r in 0..n {
        let y = D::get(POS, r, 1);
        if r % 100 == k && y > -1.0e9 {
            D::set(POS, r, 0, D::get(POS, r, 0) + dt);
        }
    }
}

#[inline(always)]
fn k4<D: Data>(dt: f32) {
    // Move a little toward the target entity (host resolves handles to rows,
    // u32::MAX = no valid target).
    let n = D::rows(POS);
    for r in 0..n {
        let t = D::get_u(TARGET, r, 0);
        if t == u32::MAX {
            continue;
        }
        for f in 0..3 {
            let p = D::get(POS, r, f);
            let tp = D::get(POS, t, f);
            D::set(POS, r, f, p + (tp - p) * dt * 0.1);
        }
    }
}

#[inline(always)]
fn k5<D: Data>(dt: f32) {
    let n = D::rows(POS);
    for r in 0..n {
        for f in 0..3 {
            D::set(POS, r, f, D::get(POS, r, f) + D::get(VEL, r, f) * dt);
        }
        let h = D::get(HEALTH, r, 0) - dt;
        D::set(HEALTH, r, 0, if h < 0.0 { 100.0 } else { h });
    }
}

#[inline(always)]
fn k6<D: Data>(frame: u32) {
    // Despawn ~1% and spawn the same number.
    let n = D::rows(POS);
    let k = frame % 100;
    for r in 0..n {
        if r % 100 == k {
            D::cmd(1, r, 0.0, 0.0, 0.0);
            D::cmd(2, 0, D::get(POS, r, 0), D::get(POS, r, 1), 1.0);
        }
    }
}

static mut ACC: f32 = 0.0;
#[inline(always)]
fn k8(dt: f32, t: f32, input: u32) -> f32 {
    // Frame globals only: integrate an internal value.
    unsafe {
        ACC += dt * if input & 1 != 0 { 2.0 } else { 1.0 } + t * 1e-6;
        ACC
    }
}

// ---------------------------------------------------------------- calls build
#[cfg(feature = "calls")]
mod imp {
    #[link(wasm_import_module = "ugc:ecs/data")]
    unsafe extern "C" {
        #[link_name = "rows"]
        fn rows(col: u32) -> u32;
        #[link_name = "get-f32"]
        fn get_f32(col: u32, row: u32, field: u32) -> f32;
        #[link_name = "set-f32"]
        fn set_f32(col: u32, row: u32, field: u32, v: f32);
        #[link_name = "get-u32"]
        fn get_u32(col: u32, row: u32, field: u32) -> u32;
        #[link_name = "cmd"]
        fn cmd(op: u32, a: u32, x: f32, y: f32, z: f32);
    }
    pub struct Calls;
    impl super::Data for Calls {
        #[inline(always)]
        fn rows(c: u32) -> u32 {
            unsafe { rows(c) }
        }
        #[inline(always)]
        fn get(c: u32, r: u32, f: u32) -> f32 {
            unsafe { get_f32(c, r, f) }
        }
        #[inline(always)]
        fn set(c: u32, r: u32, f: u32, v: f32) {
            unsafe { set_f32(c, r, f, v) }
        }
        #[inline(always)]
        fn get_u(c: u32, r: u32, f: u32) -> u32 {
            unsafe { get_u32(c, r, f) }
        }
        #[inline(always)]
        fn cmd(op: u32, a: u32, x: f32, y: f32, z: f32) {
            unsafe { cmd(op, a, x, y, z) }
        }
    }
    pub type D = Calls;
}

// ------------------------------------------------------------------ mem build
#[cfg(feature = "mem")]
mod imp {
    use super::*;
    // Column buffers owned by the guest. Fixed packed layouts defined by the
    // SDK: POS/VEL = [f32; 3] per row, HEALTH = f32, TARGET = u32.
    pub static mut COLS: [(*mut u32, u32); 4] = [(core::ptr::null_mut(), 0); 4];
    pub static mut BUFS: [Vec<u32>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    pub static mut CMDS: Vec<[u32; 5]> = Vec::new();
    const WIDTH: [u32; 4] = [3, 3, 1, 1];

    pub struct Mem;
    impl super::Data for Mem {
        #[inline(always)]
        fn rows(c: u32) -> u32 {
            unsafe { COLS[c as usize].1 }
        }
        #[inline(always)]
        fn get(c: u32, r: u32, f: u32) -> f32 {
            f32::from_bits(Self::get_u(c, r, f))
        }
        #[inline(always)]
        fn set(c: u32, r: u32, f: u32, v: f32) {
            unsafe {
                let (p, n) = COLS[c as usize];
                assert!(r < n);
                *p.add((r * WIDTH[c as usize] + f) as usize) = v.to_bits();
            }
        }
        #[inline(always)]
        fn get_u(c: u32, r: u32, f: u32) -> u32 {
            unsafe {
                let (p, n) = COLS[c as usize];
                assert!(r < n);
                *p.add((r * WIDTH[c as usize] + f) as usize)
            }
        }
        #[inline(always)]
        fn cmd(op: u32, a: u32, x: f32, y: f32, z: f32) {
            unsafe {
                (*core::ptr::addr_of_mut!(CMDS)).push([op, a, x.to_bits(), y.to_bits(), z.to_bits()])
            }
        }
    }
    pub type D = Mem;

    /// Host asks for a buffer for `rows` rows of column `col`; returns its
    /// address in linear memory. Reuses the buffer if it is big enough.
    #[unsafe(no_mangle)]
    pub extern "C" fn alloc(col: u32, rows: u32) -> u32 {
        unsafe {
            let c = (col & 3) as usize;
            let need = (rows * WIDTH[c]) as usize;
            let b = &mut (*core::ptr::addr_of_mut!(BUFS))[c];
            if b.len() < need {
                b.resize(need, 0);
            }
            COLS[c] = (b.as_mut_ptr(), rows);
            b.as_mut_ptr() as u32
        }
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn cmds_ptr() -> u32 {
        unsafe { (*core::ptr::addr_of!(CMDS)).as_ptr() as u32 }
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn cmds_len() -> u32 {
        unsafe { (*core::ptr::addr_of!(CMDS)).len() as u32 }
    }

    // Design E: script-only `Health` lives only in guest memory, indexed by a
    // stable slot the host assigns (here: row of POS).
    static mut HEALTH_E: Vec<f32> = Vec::new();
    #[unsafe(no_mangle)]
    pub extern "C" fn w5e(dt: f32) {
        let n = <Mem as Data>::rows(POS);
        let h = unsafe { &mut *core::ptr::addr_of_mut!(HEALTH_E) };
        if h.len() < n as usize {
            h.resize(n as usize, 100.0);
        }
        for r in 0..n {
            for f in 0..3 {
                Mem::set(POS, r, f, Mem::get(POS, r, f) + Mem::get(VEL, r, f) * dt);
            }
            let v = h[r as usize] - dt;
            h[r as usize] = if v < 0.0 { 100.0 } else { v };
        }
    }

    // Typed-slice fast path for W2 (the SDK would generate this shape):
    // iterate `&mut [[f32; 3]]` and `&[[f32; 3]]` directly.
    #[unsafe(no_mangle)]
    pub extern "C" fn w2s(dt: f32) {
        unsafe {
            let (pp, n) = COLS[POS as usize];
            let (vp, m) = COLS[VEL as usize];
            let n = n.min(m) as usize;
            let p = core::slice::from_raw_parts_mut(pp as *mut [f32; 3], n);
            let v = core::slice::from_raw_parts(vp as *const [f32; 3], n);
            for (p, v) in p.iter_mut().zip(v) {
                p[0] += v[0] * dt;
                p[1] += v[1] * dt;
                p[2] += v[2] * dt;
            }
        }
    }
}

use imp::D;

#[unsafe(no_mangle)]
pub extern "C" fn w1() -> f32 {
    k1::<D>()
}
#[unsafe(no_mangle)]
pub extern "C" fn w2(dt: f32) {
    k2::<D>(dt)
}
#[unsafe(no_mangle)]
pub extern "C" fn w3(dt: f32, frame: u32) {
    k3::<D>(dt, frame)
}
#[unsafe(no_mangle)]
pub extern "C" fn w4(dt: f32) {
    k4::<D>(dt)
}
#[unsafe(no_mangle)]
pub extern "C" fn w5(dt: f32) {
    k5::<D>(dt)
}
#[unsafe(no_mangle)]
pub extern "C" fn w6(frame: u32) {
    #[cfg(feature = "mem")]
    unsafe {
        (*core::ptr::addr_of_mut!(imp::CMDS)).clear()
    };
    k6::<D>(frame)
}
#[unsafe(no_mangle)]
pub extern "C" fn w8(dt: f32, t: f32, input: u32) -> f32 {
    k8(dt, t, input)
}
