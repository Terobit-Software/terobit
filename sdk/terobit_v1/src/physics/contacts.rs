//! Contact notices: when this module's colliders start or stop touching
//! something (see `terobit_v1_abi::notices`).
//!
//! Only colliders built with [`Collider::report_events`] send them. Each
//! physics tick's events arrive in that tick's post-physics stage; a stage
//! gets at most `CONTACT_NOTICE_CAPACITY` (128), and the rest arrive in the
//! next stages, oldest first ([`Contacts::more_queued`]).
//!
//! ```ignore
//! use terobit_v1::physics::{self, ContactKind};
//!
//! #[terobit_v1::update::post_physics]
//! fn landed() {
//!     for contact in physics::contacts() {
//!         if contact.kind() == ContactKind::Started && !contact.sensor() {
//!             log!("{:?} landed on something", contact.this());
//!         }
//!     }
//! }
//! ```
//!
//! [`Collider::report_events`]: crate::ecs::components::Collider::report_events

use core::cell::RefCell;

use terobit_v1_abi::notices::{
    ContactEvent as AbiEvent, ContactNotices, CONTACT_HAS_POINT, CONTACT_NOTICE_CAPACITY,
    CONTACT_OTHER_FOREIGN, CONTACT_OTHER_REFUSED, CONTACT_REMOVED, CONTACT_SENSOR, CONTACT_STOPPED,
};

use super::{ForeignEntity, Target};
use crate::ecs::Entity;

thread_local! {
    /// Drop spot the host writes contact notices into before every stage.
    static CONTACTS: RefCell<ContactNotices> = const { RefCell::new(ContactNotices::EMPTY) };
}

/// Whether two colliders started or stopped touching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContactKind {
    /// They started touching, or something entered a sensor.
    Started,
    /// They stopped touching, or something left a sensor, or one of them was
    /// removed ([`ContactEvent::removed`]).
    Stopped,
}

/// One of this module's colliders starting or stopping touching another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactEvent {
    kind: ContactKind,
    flags: u32,
    this: Entity,
    other: Option<Target>,
    point: Option<([f32; 3], [f32; 3])>,
}

impl ContactEvent {
    fn from_abi(event: &AbiEvent) -> Self {
        let kind = if event.kind == CONTACT_STOPPED {
            ContactKind::Stopped
        } else {
            ContactKind::Started
        };
        let foreign = event.flags & CONTACT_OTHER_FOREIGN != 0;
        let other = if event.other.is_null() {
            None
        } else if foreign {
            Some(Target::Foreign(ForeignEntity(event.other)))
        } else {
            Some(Target::Own(Entity::from_handle(event.other)))
        };
        let point = (event.flags & CONTACT_HAS_POINT != 0).then_some((event.point, event.normal));
        Self {
            kind,
            flags: event.flags,
            this: Entity::from_handle(event.this),
            other,
            point,
        }
    }

    /// whether they started or stopped touching
    #[must_use]
    pub const fn kind(&self) -> ContactKind {
        self.kind
    }

    /// One of the two colliders is a sensor: something entered or left it.
    #[must_use]
    pub const fn sensor(&self) -> bool {
        self.flags & CONTACT_SENSOR != 0
    }

    /// A stop because one of the two colliders was removed, or its entity
    /// despawned. That entity's handle is already stale.
    #[must_use]
    pub const fn removed(&self) -> bool {
        self.flags & CONTACT_REMOVED != 0
    }

    /// This module's entity, whose collider reports events. When both are
    /// this module's, the event comes once, and this is the one that
    /// reports (or was spawned first, if both do). Stale if it was
    /// despawned since.
    #[must_use]
    pub const fn this(&self) -> Entity {
        self.this
    }

    /// The entity it touched: [`Target::Own`] for one of this module's,
    /// [`Target::Foreign`] for another module's (the same read-only handle a
    /// physics query gives). `None` for an entity no module owns, for
    /// another module's when this module may hold no more read-only handles
    /// ([`other_refused`](Self::other_refused)), and for another module's
    /// already despawned that this module held no handle to.
    #[must_use]
    pub const fn other(&self) -> Option<Target> {
        self.other
    }

    /// The other entity is another module's, whether or not
    /// [`other`](Self::other) has a handle to it.
    #[must_use]
    pub const fn other_is_foreign(&self) -> bool {
        self.flags & CONTACT_OTHER_FOREIGN != 0
    }

    /// The other entity is another module's, and this module holds as many
    /// read-only handles as it may, so [`other`](Self::other) is `None`.
    /// Releasing some (`ForeignEntity::release`) lets later events have
    /// them.
    #[must_use]
    pub const fn other_refused(&self) -> bool {
        self.flags & CONTACT_OTHER_REFUSED != 0
    }

    /// Where two solid colliders started touching, in world space: the
    /// deepest contact point. Only on [`ContactKind::Started`] without a
    /// sensor.
    #[must_use]
    pub fn point(&self) -> Option<[f32; 3]> {
        self.point.map(|(point, _)| point)
    }

    /// The unit contact normal with [`point`](Self::point), pointing from
    /// the other entity toward this one: its surface normal there, so a box
    /// landing on the ground gets `[0, 1, 0]`.
    #[must_use]
    pub fn normal(&self) -> Option<[f32; 3]> {
        self.point.map(|(_, normal)| normal)
    }
}

/// This stage's contact events, oldest first. See [`contacts`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contacts {
    events: Vec<ContactEvent>,
    next: usize,
    more_queued: bool,
    dropped: u32,
}

impl Contacts {
    /// More events were queued than fit; the rest come in the next stages.
    #[must_use]
    pub const fn more_queued(&self) -> bool {
        self.more_queued
    }

    /// Events the host dropped since the last stage because this module had
    /// too many unread (`MAX_MODULE_CONTACT_NOTICES`, 4,096). They are lost.
    #[must_use]
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    /// The events not yet iterated.
    #[must_use]
    pub fn as_slice(&self) -> &[ContactEvent] {
        self.events.get(self.next..).unwrap_or(&[])
    }
}

impl Iterator for Contacts {
    type Item = ContactEvent;

    fn next(&mut self) -> Option<ContactEvent> {
        let event = self.events.get(self.next).copied()?;
        self.next += 1;
        Some(event)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.as_slice().len();
        (left, Some(left))
    }
}

impl ExactSizeIterator for Contacts {}

/// The contact events the host wrote before this stage.
///
/// Each tick's events arrive in that tick's post-physics stage, so read them
/// there; events that didn't fit come in the next stages (any stage). The host
/// rewrites the list before every stage, so each event is reported once.
#[must_use]
pub fn contacts() -> Contacts {
    CONTACTS.with_borrow(|notices| {
        let count = (notices.count as usize).min(CONTACT_NOTICE_CAPACITY);
        Contacts {
            events: notices
                .events
                .iter()
                .take(count)
                .map(ContactEvent::from_abi)
                .collect(),
            next: 0,
            more_queued: notices.overflow != 0,
            dropped: notices.dropped,
        }
    })
}

#[cfg(test)]
pub fn write(notices: &ContactNotices) {
    CONTACTS.with_borrow_mut(|n| *n = *notices);
}

// Name matches `terobit_v1_abi::endpoints::CONTACT_NOTICES_PTR_ENDPOINT`.
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_contact_notices_ptr() -> i32 {
    CONTACTS.with(|notices| notices.as_ptr() as i32)
}

#[cfg(test)]
mod tests {
    use terobit_v1_abi::{
        handles::{Handle, NULL_HANDLE},
        notices::CONTACT_STARTED,
    };

    use super::*;

    fn handle(slot: u32) -> Handle {
        Handle {
            slot,
            generation: 1,
        }
    }

    #[test]
    fn contacts_reads_each_kind_of_other() {
        let mut notices = ContactNotices::EMPTY;
        notices.count = 4;
        notices.overflow = 1;
        notices.dropped = 9;
        notices.events[0] = AbiEvent {
            kind: CONTACT_STARTED,
            flags: CONTACT_HAS_POINT,
            this: handle(1),
            other: handle(2),
            point: [1.0, 2.0, 3.0],
            normal: [0.0, 1.0, 0.0],
        };
        notices.events[1] = AbiEvent {
            kind: CONTACT_STOPPED,
            flags: CONTACT_OTHER_FOREIGN | CONTACT_REMOVED,
            this: handle(1),
            other: handle(3),
            point: [0.0; 3],
            normal: [0.0; 3],
        };
        notices.events[2] = AbiEvent {
            kind: CONTACT_STARTED,
            flags: CONTACT_OTHER_FOREIGN | CONTACT_OTHER_REFUSED | CONTACT_SENSOR,
            this: handle(4),
            other: NULL_HANDLE,
            point: [0.0; 3],
            normal: [0.0; 3],
        };
        notices.events[3] = AbiEvent {
            kind: CONTACT_STOPPED,
            flags: 0,
            this: handle(4),
            other: NULL_HANDLE,
            point: [0.0; 3],
            normal: [0.0; 3],
        };
        notices.events[4].this = handle(77);
        write(&notices);

        let contacts = contacts();
        assert!(contacts.more_queued());
        assert_eq!(contacts.dropped(), 9);
        let events: Vec<_> = contacts.collect();
        assert_eq!(events.len(), 4);

        let own = events[0];
        assert_eq!(own.kind(), ContactKind::Started);
        assert_eq!(own.this().slot(), 1);
        assert!(matches!(own.other(), Some(Target::Own(e)) if e.slot() == 2));
        assert_eq!(own.point(), Some([1.0, 2.0, 3.0]));
        assert_eq!(own.normal(), Some([0.0, 1.0, 0.0]));
        assert!(!own.sensor() && !own.removed() && !own.other_is_foreign());

        let foreign = events[1];
        assert_eq!(foreign.kind(), ContactKind::Stopped);
        assert!(matches!(foreign.other(), Some(Target::Foreign(f)) if f.slot() == 3));
        assert!(foreign.removed() && foreign.other_is_foreign());
        assert_eq!(foreign.point(), None);

        let refused = events[2];
        assert_eq!(refused.other(), None);
        assert!(refused.other_refused() && refused.sensor());

        let host = events[3];
        assert_eq!(host.other(), None);
        assert!(!host.other_is_foreign() && !host.other_refused());
        write(&ContactNotices::EMPTY);
        assert_eq!(super::contacts().count(), 0);
    }

    #[test]
    fn a_scribbled_count_is_clamped() {
        for count in [crate::abi::u32_of(CONTACT_NOTICE_CAPACITY) + 1, u32::MAX] {
            let mut notices = ContactNotices::EMPTY;
            notices.count = count;
            notices.events[0].kind = 99;
            write(&notices);
            let contacts = contacts();
            assert_eq!(contacts.len(), CONTACT_NOTICE_CAPACITY);
            // an unknown kind reads as a start rather than failing
            assert_eq!(contacts.as_slice()[0].kind(), ContactKind::Started);
        }
        write(&ContactNotices::EMPTY);
    }
}
