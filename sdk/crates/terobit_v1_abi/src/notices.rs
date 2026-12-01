//! Notices the HOST writes into GUEST buffers before every update stage:
//! despawn notices ([`DespawnNotices`]) and contact notices
//! ([`ContactNotices`]).
//!
//! # Despawn notices
//!
//! Handles of the GUEST's entities that something other than its own
//! [`DESPAWN`](crate::commands::DESPAWN) removed.
//!
//! When host code, a parent's despawn or a scene unload removes an entity a
//! module spawned, the HOST frees the slot, bumps its generation and queues
//! the handle for that module. Before every update stage it writes up to
//! [`DESPAWN_NOTICE_CAPACITY`] of them into the [`DespawnNotices`] the GUEST
//! exports (see
//! [`DESPAWN_NOTICES_PTR_ENDPOINT`](crate::endpoints::DESPAWN_NOTICES_PTR_ENDPOINT)),
//! overwriting the previous stage's. If more are queued, `overflow` is 1 and
//! the rest come in the next stages.
//!
//! The handles are already stale when the GUEST reads them: they only say
//! which entity is gone. A module's own `DESPAWN` never produces a notice.
//!
//! The HOST never reads this buffer back.
//!
//! # Contact notices
//!
//! When a collider with `report_events` 1 (see
//! [`Collider`](crate::ecs::components::collider::Collider)) starts or stops
//! touching another collider, the module that owns its entity is sent a
//! [`ContactEvent`]. The HOST queues the events of each physics tick for the
//! module right after the step, in a fixed order, and writes up to
//! [`CONTACT_NOTICE_CAPACITY`] of them into the [`ContactNotices`] the GUEST
//! exports (see
//! [`CONTACT_NOTICES_PTR_ENDPOINT`](crate::endpoints::CONTACT_NOTICES_PTR_ENDPOINT))
//! before every update stage, overwriting the previous stage's. So a tick's
//! events arrive in that tick's post-physics stage, and whatever didn't fit
//! comes in the next stages, with `overflow` 1 until the queue is empty.
//!
//! The queue holds a bounded number of events per module; events past it
//! are dropped and counted in `dropped`, which the next write reports and
//! resets.
//!
//! - `this` is the module's own entity. A contact between two of its own
//!   entities is one event, not two: `this` is the one whose collider
//!   reports events (the one spawned first if both do)
//! - `other` is the module's own handle for its own entity, a read-only
//!   handle (flag [`CONTACT_OTHER_FOREIGN`]) for another module's entity,
//!   the same one a physics query returns, or
//!   [`NULL_HANDLE`](crate::handles::NULL_HANDLE) for an entity no module
//!   owns. Read-only handles follow the query rules: past the module's cap
//!   `other` is null with [`CONTACT_OTHER_REFUSED`]
//! - an event about an entity that was despawned (in the same tick, or
//!   before the event was read) still arrives: its handle is already stale,
//!   or null for another module's entity the module held no handle to. A
//!   collider removed mid-contact gives a stop with [`CONTACT_REMOVED`]
//!
//! The HOST never reads this buffer back.

use crate::handles::Handle;

/// Max handles one [`DespawnNotices`] holds.
pub const DESPAWN_NOTICE_CAPACITY: usize = 64;

/// Handles despawned since the previous stage, written by the HOST.
///
/// | bytes                                 | field                                      |
/// |---------------------------------------|--------------------------------------------|
/// | `u32` (LE)                            | `count`, at most [`DESPAWN_NOTICE_CAPACITY`] |
/// | `u32` (LE)                            | `overflow`, 1 if more are queued, else 0   |
/// | `[Handle; DESPAWN_NOTICE_CAPACITY]`   | `handles`, only `..count` are valid        |
///
/// [`DESPAWN_NOTICES_LEN`] bytes (520), no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DespawnNotices {
    /// how many handles are valid, at most [`DESPAWN_NOTICE_CAPACITY`]
    pub count: u32,
    /// 1 if more are queued, else 0
    pub overflow: u32,
    /// the despawned handles; only `..count` are valid
    pub handles: [Handle; DESPAWN_NOTICE_CAPACITY],
}

impl DespawnNotices {
    /// No notices, the GUEST's state before the HOST first writes it.
    pub const EMPTY: Self = Self {
        count: 0,
        overflow: 0,
        handles: [Handle {
            slot: 0,
            generation: 0,
        }; DESPAWN_NOTICE_CAPACITY],
    };
}

/// Byte length of [`DespawnNotices`].
pub const DESPAWN_NOTICES_LEN: usize = core::mem::size_of::<DespawnNotices>();

const _: () =
    assert!(DESPAWN_NOTICES_LEN == 8 + crate::handles::HANDLE_LEN * DESPAWN_NOTICE_CAPACITY);
const _: () = assert!(core::mem::offset_of!(DespawnNotices, handles) == 8);

/// Max events one [`ContactNotices`] holds.
pub const CONTACT_NOTICE_CAPACITY: usize = 128;

/// [`ContactEvent::kind`]: the two colliders started touching (or a sensor
/// started overlapping).
pub const CONTACT_STARTED: u32 = 0;
/// [`ContactEvent::kind`]: the two colliders stopped touching.
pub const CONTACT_STOPPED: u32 = 1;

/// [`ContactEvent::flags`]: one of the two colliders is a sensor. Sensors
/// never get a point or normal.
pub const CONTACT_SENSOR: u32 = 1 << 0;
/// [`ContactEvent::flags`]: a stop because one of the two colliders was
/// removed (its component, or its entity despawned).
pub const CONTACT_REMOVED: u32 = 1 << 1;
/// [`ContactEvent::flags`]: `other` is an entity another module owns, and
/// `other` is a read-only handle to it (or null with
/// [`CONTACT_OTHER_REFUSED`], or null if it was already despawned).
pub const CONTACT_OTHER_FOREIGN: u32 = 1 << 2;
/// [`ContactEvent::flags`]: the module holds as many read-only handles as it
/// may, so `other` is null.
pub const CONTACT_OTHER_REFUSED: u32 = 1 << 3;
/// [`ContactEvent::flags`]: `point` and `normal` are set. Only on starts of
/// contacts between two solid colliders.
pub const CONTACT_HAS_POINT: u32 = 1 << 4;
/// Every flag the HOST may set.
pub const CONTACT_FLAG_ALL: u32 = CONTACT_SENSOR
    | CONTACT_REMOVED
    | CONTACT_OTHER_FOREIGN
    | CONTACT_OTHER_REFUSED
    | CONTACT_HAS_POINT;

/// One contact starting or stopping, as the module that owns `this` sees it.
///
/// | offset | bytes        | field                                          |
/// |--------|--------------|------------------------------------------------|
/// | 0      | `u32` (LE)   | `kind`, [`CONTACT_STARTED`] or [`CONTACT_STOPPED`] |
/// | 4      | `u32` (LE)   | `flags`, `CONTACT_*` bits                      |
/// | 8      | `Handle`     | `this`, the module's own entity                |
/// | 16     | `Handle`     | `other`, the entity it touched                 |
/// | 24     | `[f32; 3]`   | `point`, world space, with [`CONTACT_HAS_POINT`] |
/// | 36     | `[f32; 3]`   | `normal`, unit length, with [`CONTACT_HAS_POINT`] |
///
/// [`CONTACT_EVENT_LEN`] bytes (48), no padding.
///
/// `point` is the deepest contact point, halfway between the two surfaces;
/// `normal` points from `other` toward `this` (other's surface normal
/// there, so a box landing on the ground gets `[0, 1, 0]`). Both are as the
/// narrow phase found them during the step. Without
/// [`CONTACT_HAS_POINT`] both are zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ContactEvent {
    /// [`CONTACT_STARTED`] or [`CONTACT_STOPPED`]
    pub kind: u32,
    /// `CONTACT_*` bits
    pub flags: u32,
    /// the module's own entity
    pub this: Handle,
    /// the entity it touched
    pub other: Handle,
    /// the contact point in world space, with [`CONTACT_HAS_POINT`]
    pub point: [f32; 3],
    /// the unit normal from `other` toward `this`, with [`CONTACT_HAS_POINT`]
    pub normal: [f32; 3],
}

/// Byte length of [`ContactEvent`].
pub const CONTACT_EVENT_LEN: usize = core::mem::size_of::<ContactEvent>();

const _: () = assert!(CONTACT_EVENT_LEN == 48);
const _: () = assert!(core::mem::offset_of!(ContactEvent, this) == 8);
const _: () = assert!(core::mem::offset_of!(ContactEvent, other) == 16);
const _: () = assert!(core::mem::offset_of!(ContactEvent, point) == 24);
const _: () = assert!(core::mem::offset_of!(ContactEvent, normal) == 36);

/// Contact events since the previous stage, written by the HOST.
///
/// | bytes                                     | field                         |
/// |-------------------------------------------|-------------------------------|
/// | `u32` (LE)                                | `count`, at most [`CONTACT_NOTICE_CAPACITY`] |
/// | `u32` (LE)                                | `overflow`, 1 if more are queued, else 0 |
/// | `u32` (LE)                                | `dropped`, events lost to the queue cap since the last write |
/// | `[ContactEvent; CONTACT_NOTICE_CAPACITY]` | `events`, only `..count` are valid |
///
/// [`CONTACT_NOTICES_LEN`] bytes (6,156), no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ContactNotices {
    /// how many events are valid, at most [`CONTACT_NOTICE_CAPACITY`]
    pub count: u32,
    /// 1 if more are queued, else 0
    pub overflow: u32,
    /// events lost to the queue cap since the last write
    pub dropped: u32,
    /// the events; only `..count` are valid
    pub events: [ContactEvent; CONTACT_NOTICE_CAPACITY],
}

impl ContactNotices {
    /// No events, the GUEST's state before the HOST first writes it.
    pub const EMPTY: Self = Self {
        count: 0,
        overflow: 0,
        dropped: 0,
        events: [ContactEvent {
            kind: 0,
            flags: 0,
            this: Handle {
                slot: 0,
                generation: 0,
            },
            other: Handle {
                slot: 0,
                generation: 0,
            },
            point: [0.0; 3],
            normal: [0.0; 3],
        }; CONTACT_NOTICE_CAPACITY],
    };
}

/// Byte length of [`ContactNotices`].
pub const CONTACT_NOTICES_LEN: usize = core::mem::size_of::<ContactNotices>();

const _: () = assert!(CONTACT_NOTICES_LEN == 12 + CONTACT_EVENT_LEN * CONTACT_NOTICE_CAPACITY);
const _: () = assert!(core::mem::offset_of!(ContactNotices, events) == 12);
