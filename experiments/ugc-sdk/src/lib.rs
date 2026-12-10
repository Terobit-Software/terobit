//! Guest-side SDK for UGC scripts (design B2 + E, see /RESULTS.md).
//!
//! A script is a plain `wasm32-unknown-unknown` cdylib with **no imports**.
//! Every frame the host copies the components each query needs into buffers
//! the guest owns (B2), runs the system, then copies back only the rows the
//! guest marked dirty. Script-private state can live entirely in guest memory
//! ([`State`], [`EntityMap`], design E) and never crosses the boundary.
//!
//! ```ignore
//! use ugc_sdk::prelude::*;
//!
//! #[derive(Component, Clone, Copy)]
//! #[repr(C)]
//! struct Vel(Vec3);
//!
//! #[system]
//! fn integrate(time: Res<Time>, mut q: Query<(&Vel, &mut Transform)>) {
//!     for (v, mut t) in q.iter_mut() {
//!         t.translation += v.0 * time.delta_secs();
//!     }
//! }
//! ```
//!
//! ## ABI (version [`ABI_VERSION`])
//!
//! Exports, all `extern "C"`, all integers little-endian `i32`/`i64`:
//! - `ugc_abi() -> u32`
//! - `ugc_meta_<sys>() -> u64`: `ptr << 32 | len` of the system's metadata
//!   text (see [`__private::Meta`]). Must be called once before any run.
//! - `ugc_run_<sys>()`
//! - `ugc_prepare(query, rows) -> u32`: makes room for `rows` rows and returns
//!   a pointer to `[rows, entities_ptr, ncols, (data_ptr, dirty_ptr) * ncols]`
//!   (u32 each). `dirty_ptr` is 0 for read-only columns. 0 means refused.
//! - `ugc_prepare_msgs(reader, count) -> u32`: room for `count` messages.
//! - `ugc_globals() -> u32`: pointer to `{ elapsed: f64, dt: f32, frame: u32 }`.
//! - `ugc_out() -> u32`: pointer to `[ptr, len]` of the command stream the
//!   last run produced (see [`Commands`]).
//!
//! The host treats every pointer and byte here as hostile; the SDK is a
//! convenience, not part of the trusted computing base.

#![deny(unsafe_op_in_unsafe_fn)]
// Staging-only fields and helpers are unused by the direct backend.
#![cfg_attr(feature = "backend-direct", allow(dead_code))]

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Add, AddAssign, Deref, DerefMut, Mul, MulAssign, Neg, Sub, SubAssign};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{BuildHasherDefault, Hasher};

pub use ugc_sdk_macros::{Component, Message, system};

pub const ABI_VERSION: u32 = 1;

#[cfg(feature = "backend-direct")]
mod direct;
#[cfg(feature = "backend-direct")]
pub use direct::{QBufView, Ref, Mut};

pub mod prelude {
    pub use crate::{
        Changed, Commands, Component, Entity, EntityMap, Local, Message, MessageReader, MessageWriter, Mut, Quat,
        Query, Ref, Res, State, Time, Transform, Vec3, With, Without, system,
    };
}

// ---------------------------------------------------------------------------
// Plain data
// ---------------------------------------------------------------------------

/// Types whose every bit pattern is valid and that have no padding, so the
/// host can copy their bytes in and out without validation.
///
/// # Safety
/// Implementors must be `repr(C)`/`repr(transparent)`, have no padding and
/// accept any bit pattern. Use `#[derive(Component)]`/`#[derive(Message)]`,
/// which check this at compile time.
pub unsafe trait Pod: Copy + 'static {}
macro_rules! pod { ($($t:ty),*) => { $(unsafe impl Pod for $t {})* }; }
pod!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);
unsafe impl<T: Pod, const N: usize> Pod for [T; N] {}

/// Where a component lives on the host.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// An engine type (e.g. [`Transform`]); the host converts and validates it.
    Engine,
    /// Declared by this script; the host stores its bytes as an opaque,
    /// namespaced Bevy component.
    Script,
}

impl Kind {
    fn tag(self) -> char {
        match self {
            Kind::Engine => 'e',
            Kind::Script => 's',
        }
    }
}

pub trait Component: Pod {
    const NAME: &'static str;
    const KIND: Kind;
}

pub trait Message: Pod {
    const NAME: &'static str;
}

/// An entity handle. Opaque bits; the host checks every handle it gets back.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(transparent)]
pub struct Entity(pub u64);
unsafe impl Pod for Entity {}
impl Entity {
    /// The index part. Bevy's `Entity::to_bits` keeps it in the low 32 bits,
    /// bit-inverted (it is a `NonMaxU32`), so index 0 is `0xffff_ffff`.
    #[inline]
    pub const fn index(self) -> u32 {
        !(self.0 as u32)
    }
    /// The generation part (high 32 bits).
    #[inline]
    pub const fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }
    #[inline]
    pub const fn from_parts(index: u32, generation: u32) -> Self {
        Entity((!index) as u64 | (generation as u64) << 32)
    }
}

// ---------------------------------------------------------------------------
// Engine math and components (layouts mirrored by the host)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(C)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
unsafe impl Pod for Vec3 {}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    pub const ONE: Vec3 = Vec3::new(1.0, 1.0, 1.0);
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Vec3 { x, y, z }
    }
    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn length_squared(self) -> f32 {
        self.dot(self)
    }
    pub fn length(self) -> f32 {
        self.length_squared().sqrt()
    }
    pub fn normalize_or_zero(self) -> Vec3 {
        let l = self.length();
        if l > 1e-12 { self * (1.0 / l) } else { Vec3::ZERO }
    }
}
macro_rules! vop {
    ($tr:ident $f:ident $tra:ident $fa:ident $op:tt) => {
        impl $tr for Vec3 { type Output = Vec3; fn $f(self, o: Vec3) -> Vec3 { Vec3::new(self.x $op o.x, self.y $op o.y, self.z $op o.z) } }
        impl $tra for Vec3 { fn $fa(&mut self, o: Vec3) { *self = *self $op o; } }
    };
}
vop!(Add add AddAssign add_assign +);
vop!(Sub sub SubAssign sub_assign -);
impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}
impl MulAssign<f32> for Vec3 {
    fn mul_assign(&mut self, s: f32) {
        *self = *self * s;
    }
}
impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(C)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}
unsafe impl Pod for Quat {}
impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    pub fn from_rotation_y(a: f32) -> Quat {
        let (s, c) = (a * 0.5).sin_cos();
        Quat { x: 0.0, y: s, z: 0.0, w: c }
    }
    pub fn mul_quat(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }
}

/// Mirror of `bevy_transform::components::Transform` (40 bytes). The host
/// rejects writes with non-finite values and renormalizes rotation.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(C)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}
unsafe impl Pod for Transform {}
impl Component for Transform {
    const NAME: &'static str = "Transform";
    const KIND: Kind = Kind::Engine;
}
impl Transform {
    pub const IDENTITY: Transform = Transform { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Transform { translation: Vec3::new(x, y, z), ..Self::IDENTITY }
    }
}
const _: () = assert!(core::mem::size_of::<Transform>() == 40);

// ---------------------------------------------------------------------------
// Guest-global state. Wasm guests are single-threaded and the host never
// re-enters, so one UnsafeCell is enough.
// ---------------------------------------------------------------------------

struct Global<T>(UnsafeCell<T>);
// SAFETY: wasm32 guests have one thread; the host calls exports one at a time.
unsafe impl<T> Sync for Global<T> {}

#[repr(C)]
#[derive(Default)]
struct Globals {
    elapsed: f64,
    dt: f32,
    frame: u32,
}

struct Col {
    size: usize,
    writable: bool,
    buf: Vec<u64>,
    dirty: Vec<u8>,
    data: *mut u8,
}

struct QBuf {
    rows: usize,
    ents: Vec<u64>,
    cols: Vec<Col>,
    table: Vec<u32>,
    index: Option<HashMap<u64, u32, FastHash>>,
    /// Direct backend: entity bits -> (entity slot, row).
    #[cfg(feature = "backend-direct")]
    dindex: Option<HashMap<u64, (u32, u32), FastHash>>,
    /// Set by `ugc_prepare`, cleared by the run that consumes it, so a
    /// query the host didn't stage this frame reads as empty, never stale.
    prepared: bool,
}

struct Reader {
    prepared: bool,
    size: usize,
    count: usize,
    buf: Vec<u64>,
}

struct Sys {
    name: &'static str,
    meta: String,
    slots: Vec<u32>,
}

#[derive(Default)]
struct Rt {
    globals: Globals,
    systems: Vec<Sys>,
    queries: Vec<QBuf>,
    readers: Vec<Reader>,
    locals: Vec<Box<dyn Any>>,
    states: HashMap<TypeId, Box<dyn Any>>,
    out: Vec<u8>,
    out_desc: [u32; 2],
    #[cfg(feature = "backend-direct")]
    meta_ret: [u32; 2],
    cur_sys: usize,
    cur_slot: usize,
}

static RT: Global<Option<Rt>> = Global(UnsafeCell::new(None));

/// # Safety
/// Single-threaded guest; callers must not hold two results at once across a
/// call that also takes it (the SDK only does so in disjoint fields).
#[allow(clippy::mut_from_ref)]
unsafe fn rt() -> &'static mut Rt {
    // SAFETY: see `Global`.
    unsafe { (*RT.0.get()).get_or_insert_with(Rt::default) }
}

/// Upper bound on rows per query: keeps `rows * size` far from overflow.
const MAX_ROWS: usize = 1 << 22;

#[cfg(not(feature = "backend-direct"))]
#[unsafe(no_mangle)]
pub extern "C" fn ugc_abi() -> u32 {
    ABI_VERSION
}

#[cfg(not(feature = "backend-direct"))]
#[unsafe(no_mangle)]
pub extern "C" fn ugc_globals() -> u32 {
    // SAFETY: single-threaded.
    unsafe { &raw mut rt().globals as u32 }
}

#[cfg(not(feature = "backend-direct"))]
#[unsafe(no_mangle)]
pub extern "C" fn ugc_out() -> u32 {
    // SAFETY: single-threaded.
    unsafe { rt().out_desc.as_mut_ptr() as u32 }
}

#[cfg(not(feature = "backend-direct"))]
#[unsafe(no_mangle)]
pub extern "C" fn ugc_prepare(query: u32, rows: u32) -> u32 {
    // SAFETY: single-threaded.
    let rt = unsafe { rt() };
    let rows = rows as usize;
    let Some(q) = rt.queries.get_mut(query as usize) else { return 0 };
    if rows > MAX_ROWS {
        return 0;
    }
    q.rows = rows;
    q.prepared = true;
    q.index = None;
    q.ents.resize(rows, 0);
    q.table.clear();
    q.table.extend([rows as u32, q.ents.as_ptr() as u32, q.cols.len() as u32]);
    for c in &mut q.cols {
        c.buf.resize((rows * c.size).div_ceil(8).max(1), 0);
        c.data = c.buf.as_mut_ptr().cast();
        let dirty = if c.writable {
            c.dirty.clear();
            c.dirty.resize(rows.max(1), 0);
            c.dirty.as_mut_ptr() as u32
        } else {
            0
        };
        q.table.extend([c.data as u32, dirty]);
    }
    q.table.as_ptr() as u32
}

#[cfg(not(feature = "backend-direct"))]
#[unsafe(no_mangle)]
pub extern "C" fn ugc_prepare_msgs(reader: u32, count: u32) -> u32 {
    // SAFETY: single-threaded.
    let rt = unsafe { rt() };
    let Some(r) = rt.readers.get_mut(reader as usize) else { return 0 };
    let count = count as usize;
    if count > MAX_ROWS {
        return 0;
    }
    r.count = count;
    r.prepared = true;
    r.buf.resize((count * r.size).div_ceil(8).max(1), 0);
    r.buf.as_mut_ptr() as u32
}

/// Exports for one system; called by `#[system]`.
#[cfg(not(feature = "backend-direct"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __export_system {
    ($meta_s:literal, $meta_k:literal, $run_s:literal, $run_k:literal, $meta:ident, $run:ident, $meta_w:ident, $run_w:ident) => {
        #[doc(hidden)]
        #[unsafe(export_name = $meta_s)]
        pub extern "C" fn $meta_w() -> u64 {
            $meta()
        }
        #[doc(hidden)]
        #[unsafe(export_name = $run_s)]
        pub extern "C" fn $run_w() {
            $run()
        }
    };
}

/// Exports for one system; called by `#[system]`. Component exports are
/// kebab-case and take the globals as parameters.
#[cfg(feature = "backend-direct")]
#[doc(hidden)]
#[macro_export]
macro_rules! __export_system {
    ($meta_s:literal, $meta_k:literal, $run_s:literal, $run_k:literal, $meta:ident, $run:ident, $meta_w:ident, $run_w:ident) => {
        #[doc(hidden)]
        #[unsafe(export_name = $meta_k)]
        pub extern "C" fn $meta_w() -> u32 {
            $crate::__direct_meta_ret($meta())
        }
        #[doc(hidden)]
        #[unsafe(export_name = $run_k)]
        pub extern "C" fn $run_w(elapsed: f64, dt: f32, frame: u32) {
            $crate::__direct_set_globals(elapsed, dt, frame);
            $run()
        }
    };
}
#[cfg(feature = "backend-direct")]
#[doc(hidden)]
pub use direct::{meta_ret as __direct_meta_ret, set_globals as __direct_set_globals};

#[doc(hidden)]
pub mod __private {
    use super::*;

    /// Builder for a system's metadata text. One directive per line:
    ///
    /// ```text
    /// ugc 1
    /// system <name>
    /// query <id>
    ///   read|write|with|without|changed <e|s> <Name> <size> <align>
    ///   entity
    /// endquery
    /// res time
    /// commands
    /// msgw <Name> <size> <align>
    /// msgr <id> <Name> <size> <align>
    /// end
    /// ```
    pub struct Meta {
        pub(crate) sys: usize,
    }

    impl Meta {
        /// Returns `Err(packed)` when this system was already described.
        pub fn begin(name: &'static str) -> Result<Meta, u64> {
            // SAFETY: single-threaded.
            let rt = unsafe { rt() };
            if let Some(s) = rt.systems.iter().find(|s| s.name == name) {
                return Err(pack(&s.meta));
            }
            rt.systems.push(Sys { name, meta: format!("ugc {ABI_VERSION}\nsystem {name}\n"), slots: vec![] });
            Ok(Meta { sys: rt.systems.len() - 1 })
        }

        pub(crate) fn line(&mut self, l: &str) {
            // SAFETY: single-threaded.
            let s = unsafe { &mut rt().systems[self.sys] };
            s.meta.push_str(l);
            s.meta.push('\n');
        }

        pub(crate) fn slot(&mut self, v: u32) {
            // SAFETY: single-threaded.
            unsafe { rt().systems[self.sys].slots.push(v) };
        }

        pub fn finish(mut self) -> u64 {
            self.line("end");
            // SAFETY: single-threaded.
            pack(unsafe { &rt().systems[self.sys].meta })
        }
    }

    fn pack(s: &str) -> u64 {
        ((s.as_ptr() as u64) << 32) | s.len() as u64
    }

    pub fn begin_run(name: &'static str) {
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        let Some(i) = rt.systems.iter().position(|s| s.name == name) else {
            panic!("ugc: run before meta for {name}");
        };
        rt.cur_sys = i;
        rt.cur_slot = 0;
        rt.out.clear();
        rt.out_desc = [0, 0];
    }

    pub fn end_run() {
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        rt.out_desc = [rt.out.as_ptr() as u32, rt.out.len() as u32];
    }

    pub(crate) fn next_slot() -> usize {
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        let v = rt.systems[rt.cur_sys].slots[rt.cur_slot];
        rt.cur_slot += 1;
        v as usize
    }
}
use __private::{Meta, next_slot};

/// A system parameter. Implemented by the SDK only.
///
/// # Safety
/// `fetch` must only be called from a `ugc_run_*` export, after `describe`
/// ran for the same system, once per parameter and in describe order.
pub unsafe trait SystemParam {
    fn describe(m: &mut Meta);
    /// # Safety
    /// See the trait docs.
    unsafe fn fetch() -> Self;
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

#[doc(hidden)]
pub struct QMeta {
    lines: String,
    cols: Vec<(usize, bool)>,
    names: Vec<&'static str>,
}

impl QMeta {
    fn comp<T: Component>(&mut self, verb: &str) {
        let _ = writeln!(
            self.lines,
            "  {verb} {} {} {} {}",
            T::KIND.tag(),
            T::NAME,
            core::mem::size_of::<T>(),
            core::mem::align_of::<T>()
        );
    }
    fn col<T: Component>(&mut self, writable: bool) {
        assert!(!self.names.contains(&T::NAME), "ugc: {} appears twice in one query", T::NAME);
        self.names.push(T::NAME);
        self.comp::<T>(if writable { "write" } else { "read" });
        self.cols.push((core::mem::size_of::<T>(), writable));
    }
}

/// What a query fetches per row.
///
/// Like Bevy's `WorldQuery` fetch state: `state` resolves the column base
/// pointers once per run, and `at` only offsets them by the row. Keeping
/// the pointers in locals matters: the dirty-flag stores are `u8` writes,
/// which may alias anything, so pointers re-read from memory on every row
/// could not be hoisted out of the loop.
///
/// # Safety
/// `state` must consume exactly the columns `describe` declared, in order.
pub unsafe trait QueryData {
    type Item<'a>;
    type State: Copy;
    fn describe(m: &mut QMeta);
    /// # Safety
    /// `q` is a prepared view and `col` the index of this item's first column.
    unsafe fn state(q: &QBufView, col: &mut usize) -> Self::State;
    /// # Safety
    /// `row < rows`, and no other live item refers to the same row's
    /// writable columns.
    unsafe fn at<'a>(s: Self::State, row: usize) -> Self::Item<'a>;
    /// # Safety
    /// As for `state` and `at`.
    #[inline(always)]
    unsafe fn fetch<'a>(q: &'a QBufView, col: &mut usize, row: usize) -> Self::Item<'a> {
        // SAFETY: forwarded.
        unsafe { Self::at(Self::state(q, col), row) }
    }
}

/// Query data that only reads.
///
/// # Safety
/// Implementors must never hand out `&mut`.
pub unsafe trait ReadOnlyQueryData: QueryData {}

#[cfg(not(feature = "backend-direct"))]
#[doc(hidden)]
pub struct QBufView {
    ents: *const u64,
    cols: *const Col,
}

/// Read access to one component of one row. A guard rather than `&T` so
/// the same script source also works on the zero-copy path (DUAL_PATH.md),
/// where the data isn't in guest memory.
#[cfg(not(feature = "backend-direct"))]
pub struct Ref<'a, T>(&'a T);
#[cfg(not(feature = "backend-direct"))]
impl<T> Deref for Ref<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
#[cfg(not(feature = "backend-direct"))]
impl<T: Copy> Ref<'_, T> {
    /// The value, by copy.
    pub fn get(&self) -> T {
        *self.0
    }
}

#[cfg(not(feature = "backend-direct"))]
unsafe impl<T: Component> QueryData for &T {
    type Item<'a> = Ref<'a, T>;
    type State = *const T;
    fn describe(m: &mut QMeta) {
        m.col::<T>(false);
    }
    #[inline(always)]
    unsafe fn state(q: &QBufView, col: &mut usize) -> *const T {
        // SAFETY: caller contract.
        let c = unsafe { &*q.cols.add(*col) };
        *col += 1;
        c.data.cast::<T>()
    }
    #[inline(always)]
    unsafe fn at<'a>(s: *const T, row: usize) -> Ref<'a, T> {
        // SAFETY: the column holds `rows` values of T (sized at prepare), aligned to 8.
        Ref(unsafe { &*s.add(row) })
    }
}
unsafe impl<T: Component> ReadOnlyQueryData for &T {}

#[cfg(not(feature = "backend-direct"))]
unsafe impl<T: Component> QueryData for &mut T {
    type Item<'a> = Mut<'a, T>;
    type State = (*mut T, *mut u8);
    fn describe(m: &mut QMeta) {
        m.col::<T>(true);
    }
    #[inline(always)]
    unsafe fn state(q: &QBufView, col: &mut usize) -> (*mut T, *mut u8) {
        // SAFETY: caller contract.
        let c = unsafe { &*q.cols.add(*col) };
        *col += 1;
        (c.data.cast::<T>(), c.dirty.as_ptr().cast_mut())
    }
    #[inline(always)]
    unsafe fn at<'a>(s: (*mut T, *mut u8), row: usize) -> Mut<'a, T> {
        // SAFETY: as for &T; distinct rows never alias (caller contract).
        unsafe { Mut { v: &mut *s.0.add(row), dirty: &mut *s.1.add(row) } }
    }
}

#[cfg(not(feature = "backend-direct"))]
unsafe impl QueryData for Entity {
    type Item<'a> = Entity;
    type State = *const u64;
    fn describe(_: &mut QMeta) {}
    #[inline(always)]
    unsafe fn state(q: &QBufView, _: &mut usize) -> *const u64 {
        q.ents
    }
    #[inline(always)]
    unsafe fn at<'a>(s: *const u64, row: usize) -> Self::Item<'a> {
        // SAFETY: `ents` holds `rows` entries.
        Entity(unsafe { *s.add(row) })
    }
}
unsafe impl ReadOnlyQueryData for Entity {}

macro_rules! tuple_data {
    ($($t:ident),*) => {
        unsafe impl<$($t: QueryData),*> QueryData for ($($t,)*) {
            type Item<'a> = ($($t::Item<'a>,)*);
            type State = ($($t::State,)*);
            fn describe(m: &mut QMeta) { $($t::describe(m);)* }
            #[inline(always)]
            unsafe fn state(q: &QBufView, col: &mut usize) -> Self::State {
                // SAFETY: forwarded, in declaration order.
                unsafe { ($($t::state(q, col),)*) }
            }
            #[inline(always)]
            #[allow(non_snake_case)]
            unsafe fn at<'a>(s: Self::State, row: usize) -> Self::Item<'a> {
                let ($($t,)*) = s;
                // SAFETY: forwarded.
                unsafe { ($($t::at($t, row),)*) }
            }
        }
        unsafe impl<$($t: ReadOnlyQueryData),*> ReadOnlyQueryData for ($($t,)*) {}
    };
}
tuple_data!(A);
tuple_data!(A, B);
tuple_data!(A, B, C);
tuple_data!(A, B, C, D);
tuple_data!(A, B, C, D, E);
tuple_data!(A, B, C, D, E, G);
tuple_data!(A, B, C, D, E, G, H);
tuple_data!(A, B, C, D, E, G, H, I);

/// A query filter (evaluated by the host before staging).
pub trait QueryFilter {
    fn describe(m: &mut QMeta);
}
impl QueryFilter for () {
    fn describe(_: &mut QMeta) {}
}
pub struct With<T>(PhantomData<T>);
pub struct Without<T>(PhantomData<T>);
/// Rows whose `T` changed since this system last ran (Bevy semantics).
pub struct Changed<T>(PhantomData<T>);
impl<T: Component> QueryFilter for With<T> {
    fn describe(m: &mut QMeta) {
        m.comp::<T>("with");
    }
}
impl<T: Component> QueryFilter for Without<T> {
    fn describe(m: &mut QMeta) {
        m.comp::<T>("without");
    }
}
impl<T: Component> QueryFilter for Changed<T> {
    fn describe(m: &mut QMeta) {
        m.comp::<T>("changed");
    }
}
macro_rules! tuple_filter {
    ($($t:ident),*) => {
        impl<$($t: QueryFilter),*> QueryFilter for ($($t,)*) {
            fn describe(m: &mut QMeta) { $($t::describe(m);)* }
        }
    };
}
tuple_filter!(A);
tuple_filter!(A, B);
tuple_filter!(A, B, C);
tuple_filter!(A, B, C, D);

/// Mutable access to one component of one row. Writing through it marks the
/// row dirty, and only dirty rows are copied back (and flagged `Changed`).
#[cfg(not(feature = "backend-direct"))]
pub struct Mut<'a, T> {
    v: &'a mut T,
    dirty: &'a mut u8,
}
#[cfg(not(feature = "backend-direct"))]
impl<T> Deref for Mut<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.v
    }
}
#[cfg(not(feature = "backend-direct"))]
impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        *self.dirty = 1;
        self.v
    }
}
#[cfg(not(feature = "backend-direct"))]
impl<T> Mut<'_, T> {
    /// Read-modify-write without marking dirty unless the value changed.
    pub fn set_if_neq(&mut self, v: T)
    where
        T: PartialEq,
    {
        if *self.v != v {
            *self.v = v;
            *self.dirty = 1;
        }
    }
}

/// A Bevy-shaped query over the rows the host staged for this run.
pub struct Query<'w, D: QueryData, F: QueryFilter = ()> {
    q: &'w mut QBuf,
    view: QBufView,
    _p: PhantomData<(D, F)>,
}

#[cfg(not(feature = "backend-direct"))]
unsafe impl<D: QueryData, F: QueryFilter> SystemParam for Query<'_, D, F> {
    fn describe(m: &mut Meta) {
        describe_query::<D, F>(m);
    }
    unsafe fn fetch() -> Self {
        let id = next_slot();
        // SAFETY: single-threaded; each query slot is fetched once per run.
        let q = unsafe { &mut rt().queries[id] };
        if !core::mem::take(&mut q.prepared) {
            // Host didn't stage this query this frame: present it empty.
            q.rows = 0;
        }
        let view = QBufView { ents: q.ents.as_ptr(), cols: q.cols.as_ptr() };
        Query { q, view, _p: PhantomData }
    }
}

fn describe_query<D: QueryData, F: QueryFilter>(m: &mut Meta) {
    {
        let mut qm = QMeta { lines: String::new(), cols: vec![], names: vec![] };
        D::describe(&mut qm);
        F::describe(&mut qm);
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        let id = rt.queries.len();
        rt.queries.push(QBuf {
            rows: 0,
            ents: vec![],
            cols: qm
                .cols
                .iter()
                .map(|&(size, writable)| Col { size, writable, buf: vec![], dirty: vec![], data: core::ptr::null_mut() })
                .collect(),
            table: vec![],
            index: None,
            #[cfg(feature = "backend-direct")]
            dindex: None,
            prepared: false,
        });
        m.line(&format!("query {id}\n  entity\n{}endquery", qm.lines));
        m.slot(id as u32);
    }
}

#[cfg(not(feature = "backend-direct"))]
impl<D: QueryData, F: QueryFilter> Query<'_, D, F> {
    pub fn len(&self) -> usize {
        self.q.rows
    }
    pub fn is_empty(&self) -> bool {
        self.q.rows == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = D::Item<'_>>
    where
        D: ReadOnlyQueryData,
    {
        // SAFETY: read-only items may alias; the view is prepared.
        let s = unsafe { D::state(&self.view, &mut 0) };
        (0..self.q.rows).map(move |r| unsafe { D::at(s, r) })
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = D::Item<'_>> {
        // SAFETY: every row is yielded once, so writable items never alias;
        // `&mut self` keeps `get_mut` from overlapping.
        let s = unsafe { D::state(&self.view, &mut 0) };
        (0..self.q.rows).map(move |r| unsafe { D::at(s, r) })
    }

    fn row_of(&mut self, e: Entity) -> Option<usize> {
        let q = &mut *self.q;
        let idx = q.index.get_or_insert_with(|| {
            let mut m = HashMap::with_capacity_and_hasher(q.rows, FastHash::default());
            for (i, &e) in q.ents[..q.rows].iter().enumerate() {
                m.insert(e, i as u32);
            }
            m
        });
        idx.get(&e.0).map(|&r| r as usize)
    }

    pub fn get(&mut self, e: Entity) -> Option<D::Item<'_>>
    where
        D: ReadOnlyQueryData,
    {
        let r = self.row_of(e)?;
        // SAFETY: r < rows.
        Some(unsafe { D::fetch(&self.view, &mut 0, r) })
    }

    pub fn get_mut(&mut self, e: Entity) -> Option<D::Item<'_>> {
        let r = self.row_of(e)?;
        // SAFETY: r < rows; `&mut self` makes this the only live item.
        Some(unsafe { D::fetch(&self.view, &mut 0, r) })
    }

    pub fn contains(&mut self, e: Entity) -> bool {
        self.row_of(e).is_some()
    }

    pub fn single_mut(&mut self) -> Option<D::Item<'_>> {
        if self.q.rows != 1 {
            return None;
        }
        // SAFETY: one row.
        Some(unsafe { D::fetch(&self.view, &mut 0, 0) })
    }
}

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

/// Host-provided read-only resource.
pub trait Resource: 'static {
    #[doc(hidden)]
    const DIRECTIVE: &'static str;
    #[doc(hidden)]
    fn get() -> &'static Self;
}

pub struct Res<'w, T: Resource>(&'w T);
impl<T: Resource> Deref for Res<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
unsafe impl<T: Resource> SystemParam for Res<'_, T> {
    fn describe(m: &mut Meta) {
        m.line(T::DIRECTIVE);
    }
    unsafe fn fetch() -> Self {
        Res(T::get())
    }
}

/// Frame time, written by the host before each run.
#[repr(C)]
pub struct Time {
    _g: Globals,
}
impl Resource for Time {
    const DIRECTIVE: &'static str = "res time";
    fn get() -> &'static Time {
        // SAFETY: Time is a repr(C) wrapper of Globals.
        unsafe { &*(&raw const rt().globals).cast::<Time>() }
    }
}
impl Time {
    pub fn delta_secs(&self) -> f32 {
        self._g.dt
    }
    pub fn elapsed_secs_f64(&self) -> f64 {
        self._g.elapsed
    }
    pub fn elapsed_secs(&self) -> f32 {
        self._g.elapsed as f32
    }
    pub fn frame(&self) -> u32 {
        self._g.frame
    }
}

// ---------------------------------------------------------------------------
// Guest-only state (design E): never staged, never crosses the boundary.
// ---------------------------------------------------------------------------

/// Per-system state, like Bevy's `Local`.
pub struct Local<'s, T: Default + 'static>(&'s mut T);
impl<T: Default + 'static> Deref for Local<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
impl<T: Default + 'static> DerefMut for Local<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0
    }
}
unsafe impl<T: Default + 'static> SystemParam for Local<'_, T> {
    fn describe(m: &mut Meta) {
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        rt.locals.push(Box::new(T::default()));
        m.slot((rt.locals.len() - 1) as u32);
    }
    unsafe fn fetch() -> Self {
        let i = next_slot();
        // SAFETY: single-threaded; one slot per param.
        let b = unsafe { &mut rt().locals[i] };
        Local(b.downcast_mut::<T>().expect("ugc: local type"))
    }
}

/// Script-wide state shared by every system of this script, keyed by type
/// (a guest-memory resource). Pair with [`EntityMap`] to keep per-entity
/// script data out of the ECS entirely (design E).
pub struct State<'s, T: Default + 'static>(&'s mut T);
impl<T: Default + 'static> Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
impl<T: Default + 'static> DerefMut for State<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0
    }
}
unsafe impl<T: Default + 'static> SystemParam for State<'_, T> {
    fn describe(_: &mut Meta) {}
    unsafe fn fetch() -> Self {
        // SAFETY: single-threaded. Two `State<T>` of the same T in one system
        // would alias, so that is rejected here.
        let rt = unsafe { rt() };
        let b = rt.states.entry(TypeId::of::<T>()).or_insert_with(|| Box::new(T::default()));
        let p: *mut T = b.downcast_mut::<T>().expect("ugc: state type");
        // SAFETY: the box is never removed, so the pointer outlives the run.
        State(unsafe { &mut *p })
    }
}

/// `u64`-keyed hash map with a cheap hasher (entity bits are already well
/// mixed in the low bits, so SipHash would only cost time).
#[derive(Default, Clone, Copy)]
pub struct FastHasher(u64);
impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (v ^ (v >> 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}
pub type FastHash = BuildHasherDefault<FastHasher>;

/// Script-private per-entity data (design E): a dense array indexed by the
/// entity's index, with the generation stored beside each value.
///
/// - Lookups and inserts are one bounds check, one generation compare and
///   one array access, with no hashing.
/// - A slot whose entity has despawned is never returned: the stored
///   generation no longer matches. Its value is replaced when Bevy reuses the
///   index, so it lingers only until then. Bevy (0.20) returns freed indices
///   to its free list in batches of 128 and reuses them before minting new
///   ones, so the array stays bounded by the peak number of live entities
///   plus about 128.
/// - To drop stale values sooner, call [`EntityMap::retain`] with a liveness
///   test, for example `|e, _| q.contains(e)`.
/// - Indices come from the host, so the array grows to the largest index
///   seen. A forged `Entity` with a huge index only grows this array until
///   the store's memory limit traps the script.
pub struct EntityMap<T> {
    gens: Vec<u32>,
    vals: Vec<Option<T>>,
    len: usize,
}
impl<T> Default for EntityMap<T> {
    fn default() -> Self {
        EntityMap { gens: Vec::new(), vals: Vec::new(), len: 0 }
    }
}

impl<T> EntityMap<T> {
    pub fn new() -> Self {
        Self::default()
    }
    /// Number of live entries (stale entries of despawned entities whose
    /// index has not been reused yet are counted until replaced or retained
    /// away).
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    #[inline]
    fn slot(&self, e: Entity) -> Option<usize> {
        let i = e.index() as usize;
        match self.vals.get(i) {
            Some(Some(_)) if self.gens[i] == e.generation() => Some(i),
            _ => None,
        }
    }
    #[inline]
    pub fn contains_key(&self, e: Entity) -> bool {
        self.slot(e).is_some()
    }
    #[inline]
    pub fn get(&self, e: Entity) -> Option<&T> {
        let i = self.slot(e)?;
        self.vals[i].as_ref()
    }
    #[inline]
    pub fn get_mut(&mut self, e: Entity) -> Option<&mut T> {
        let i = self.slot(e)?;
        self.vals[i].as_mut()
    }
    /// Make room for index `i`; returns it.
    #[inline]
    fn grow(&mut self, i: usize) -> usize {
        if i >= self.vals.len() {
            let n = (i + 1).max(self.vals.len() * 2).max(16);
            self.gens.resize(n, 0);
            self.vals.resize_with(n, || None);
        }
        i
    }
    /// Insert, returning the previous value for this same entity. A stale
    /// value left by a despawned entity with the same index is dropped.
    pub fn insert(&mut self, e: Entity, v: T) -> Option<T> {
        let i = self.grow(e.index() as usize);
        let same = self.gens[i] == e.generation();
        self.gens[i] = e.generation();
        let old = self.vals[i].replace(v);
        match old {
            Some(o) if same => Some(o),
            Some(_) => None,
            None => {
                self.len += 1;
                None
            }
        }
    }
    pub fn remove(&mut self, e: Entity) -> Option<T> {
        let i = self.slot(e)?;
        self.len -= 1;
        self.vals[i].take()
    }
    /// The value for `e`, inserting `f()` first if there is none.
    #[inline]
    pub fn get_or_insert_with(&mut self, e: Entity, f: impl FnOnce() -> T) -> &mut T {
        let i = self.grow(e.index() as usize);
        let g = e.generation();
        let live = self.vals[i].is_some();
        if !live || self.gens[i] != g {
            if !live {
                self.len += 1;
            }
            self.gens[i] = g;
            self.vals[i] = Some(f());
        }
        // The slot was just filled if it was empty.
        self.vals[i].as_mut().unwrap()
    }
    /// `HashMap`-style entry: `map.entry(e).or_insert(v)`.
    #[inline]
    pub fn entry(&mut self, e: Entity) -> EntityMapEntry<'_, T> {
        EntityMapEntry { map: self, e }
    }
    /// Keep only the entries for which `f` returns true.
    pub fn retain(&mut self, mut f: impl FnMut(Entity, &mut T) -> bool) {
        for i in 0..self.vals.len() {
            if let Some(v) = &mut self.vals[i] {
                if !f(Entity::from_parts(i as u32, self.gens[i]), v) {
                    self.vals[i] = None;
                    self.len -= 1;
                }
            }
        }
    }
    pub fn clear(&mut self) {
        self.vals.iter_mut().for_each(|v| *v = None);
        self.len = 0;
    }
    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        let gens = &self.gens;
        self.vals
            .iter()
            .enumerate()
            .filter_map(move |(i, v)| v.as_ref().map(|v| (Entity::from_parts(i as u32, gens[i]), v)))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        let gens = &self.gens;
        self.vals
            .iter_mut()
            .enumerate()
            .filter_map(move |(i, v)| v.as_mut().map(|v| (Entity::from_parts(i as u32, gens[i]), v)))
    }
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.vals.iter().filter_map(Option::as_ref)
    }
}

/// See [`EntityMap::entry`].
pub struct EntityMapEntry<'a, T> {
    map: &'a mut EntityMap<T>,
    e: Entity,
}
impl<'a, T> EntityMapEntry<'a, T> {
    #[inline]
    pub fn or_insert(self, v: T) -> &'a mut T {
        self.map.get_or_insert_with(self.e, || v)
    }
    #[inline]
    pub fn or_insert_with(self, f: impl FnOnce() -> T) -> &'a mut T {
        self.map.get_or_insert_with(self.e, f)
    }
    #[inline]
    pub fn or_default(self) -> &'a mut T
    where
        T: Default,
    {
        self.map.get_or_insert_with(self.e, T::default)
    }
}

#[cfg(test)]
mod entity_map_tests {
    use super::*;

    #[test]
    fn generation_check_and_reuse() {
        // Bevy's bits for index 1, generation 0 (checked against bevy_ecs 0.20.1).
        assert_eq!(Entity(0xffff_fffe).index(), 1);
        assert_eq!(Entity::from_parts(1, 0).0, 0xffff_fffe);
        let mut m = EntityMap::new();
        let a = Entity::from_parts(3, 0);
        let a2 = Entity::from_parts(3, 1);
        assert_eq!(m.insert(a, 1.0f32), None);
        assert_eq!(m.get(a), Some(&1.0));
        assert_eq!(m.get(a2), None, "stale generation must not be visible");
        assert_eq!(m.insert(a2, 2.0), None, "replacing a stale value is not an update");
        assert_eq!(m.len(), 1);
        assert_eq!(m.get(a), None);
        *m.entry(a2).or_insert(9.0) += 1.0;
        assert_eq!(m.get(a2), Some(&3.0));
        let b = Entity::from_parts(100, 7);
        *m.entry(b).or_default() += 5.0;
        assert_eq!(m.len(), 2);
        assert_eq!(m.remove(a), None);
        assert_eq!(m.remove(a2), Some(3.0));
        m.retain(|e, _| e != b);
        assert!(m.is_empty() && m.iter().next().is_none());
    }
}

// ---------------------------------------------------------------------------
// Commands and messages: one byte stream per run, applied by the host at the
// next sync point after validating every entry.
// ---------------------------------------------------------------------------

pub mod op {
    pub const SPAWN: u8 = 1;
    pub const DESPAWN: u8 = 2;
    pub const INSERT: u8 = 3;
    pub const REMOVE: u8 = 4;
    pub const MESSAGE: u8 = 5;
}

fn out() -> &'static mut Vec<u8> {
    // SAFETY: single-threaded.
    unsafe { &mut rt().out }
}

fn put_name(o: &mut Vec<u8>, kind: Option<Kind>, name: &str) {
    if let Some(k) = kind {
        o.push(k.tag() as u8);
    }
    o.push(name.len() as u8);
    o.extend_from_slice(name.as_bytes());
}

fn put_value<T: Pod>(o: &mut Vec<u8>, v: &T) {
    let n = core::mem::size_of::<T>();
    o.extend_from_slice(&(n as u32).to_le_bytes());
    // SAFETY: Pod has no padding, so every byte is initialized.
    o.extend_from_slice(unsafe { core::slice::from_raw_parts((v as *const T).cast::<u8>(), n) });
}

fn put_comp<T: Component>(o: &mut Vec<u8>, v: &T) {
    put_name(o, Some(T::KIND), T::NAME);
    put_value(o, v);
}

/// A set of components to spawn together.
pub trait Bundle {
    const LEN: u16;
    #[doc(hidden)]
    fn write(&self, o: &mut Vec<u8>);
}
macro_rules! tuple_bundle {
    ($($t:ident $i:tt),*) => {
        impl<$($t: Component),*> Bundle for ($($t,)*) {
            const LEN: u16 = [$($i),*].len() as u16;
            fn write(&self, o: &mut Vec<u8>) { $(put_comp(o, &self.$i);)* }
        }
    };
}
tuple_bundle!(A 0);
tuple_bundle!(A 0, B 1);
tuple_bundle!(A 0, B 1, C 2);
tuple_bundle!(A 0, B 1, C 2, D 3);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4, G 5);

/// Deferred structural changes, like Bevy's `Commands`. The host enforces
/// ownership (scripts can only despawn entities they spawned, or touch
/// their own components) and per-frame caps.
pub struct Commands<'w>(PhantomData<&'w ()>);
unsafe impl SystemParam for Commands<'_> {
    fn describe(m: &mut Meta) {
        m.line("commands");
    }
    unsafe fn fetch() -> Self {
        Commands(PhantomData)
    }
}
impl Commands<'_> {
    pub fn spawn<B: Bundle>(&mut self, b: B) {
        let o = out();
        o.push(op::SPAWN);
        o.extend_from_slice(&B::LEN.to_le_bytes());
        b.write(o);
    }
    pub fn despawn(&mut self, e: Entity) {
        let o = out();
        o.push(op::DESPAWN);
        o.extend_from_slice(&e.0.to_le_bytes());
    }
    pub fn insert<T: Component>(&mut self, e: Entity, c: T) {
        let o = out();
        o.push(op::INSERT);
        o.extend_from_slice(&e.0.to_le_bytes());
        put_comp(o, &c);
    }
    pub fn remove<T: Component>(&mut self, e: Entity) {
        let o = out();
        o.push(op::REMOVE);
        o.extend_from_slice(&e.0.to_le_bytes());
        put_name(o, Some(T::KIND), T::NAME);
    }
}

pub struct MessageWriter<'w, M: Message>(PhantomData<&'w M>);
unsafe impl<M: Message> SystemParam for MessageWriter<'_, M> {
    fn describe(m: &mut Meta) {
        m.line(&format!("msgw {} {} {}", M::NAME, core::mem::size_of::<M>(), core::mem::align_of::<M>()));
    }
    unsafe fn fetch() -> Self {
        MessageWriter(PhantomData)
    }
}
impl<M: Message> MessageWriter<'_, M> {
    pub fn write(&mut self, m: M) {
        let o = out();
        o.push(op::MESSAGE);
        put_name(o, None, M::NAME);
        put_value(o, &m);
    }
}

/// Reads messages written since this system last ran (by any script that
/// declares the same message name, in this script's namespace).
pub struct MessageReader<'w, M: Message> {
    r: &'w Reader,
    _p: PhantomData<M>,
}
unsafe impl<M: Message> SystemParam for MessageReader<'_, M> {
    fn describe(m: &mut Meta) {
        // SAFETY: single-threaded.
        let rt = unsafe { rt() };
        rt.readers.push(Reader { prepared: false, size: core::mem::size_of::<M>(), count: 0, buf: vec![] });
        let id = rt.readers.len() - 1;
        m.line(&format!("msgr {id} {} {} {}", M::NAME, core::mem::size_of::<M>(), core::mem::align_of::<M>()));
        m.slot(id as u32);
    }
    unsafe fn fetch() -> Self {
        let id = next_slot();
        // SAFETY: single-threaded.
        let r = unsafe { &mut rt().readers[id] };
        if !core::mem::take(&mut r.prepared) {
            r.count = 0;
        }
        MessageReader { r, _p: PhantomData }
    }
}
impl<M: Message> MessageReader<'_, M> {
    pub fn read(&mut self) -> impl Iterator<Item = &M> {
        let n = self.r.count;
        // SAFETY: buf holds `count` messages of size_of::<M>() bytes, 8-aligned.
        let s = unsafe { core::slice::from_raw_parts(self.r.buf.as_ptr().cast::<M>(), n) };
        s.iter()
    }
    pub fn len(&self) -> usize {
        self.r.count
    }
    pub fn is_empty(&self) -> bool {
        self.r.count == 0
    }
}
