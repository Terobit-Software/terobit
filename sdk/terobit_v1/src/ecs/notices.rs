//! Guest side of despawn notices (see `terobit_v1_abi::notices`).

use core::cell::RefCell;

use terobit_v1_abi::notices::{DespawnNotices, DESPAWN_NOTICE_CAPACITY};

use crate::ecs::Entity;

thread_local! {
    /// Drop spot the host writes notices into before every stage.
    static NOTICES: RefCell<DespawnNotices> = const { RefCell::new(DespawnNotices::EMPTY) };
}

/// This module's entities that something other than its own
/// [`Entity::despawn`] removed: host code, a parent's despawn, a scene
/// unload. See [`despawned`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Despawned {
    entities: Vec<Entity>,
    more_queued: bool,
}

impl Despawned {
    /// The entities that are gone. Their handles are already stale: using
    /// one in a command gets the whole buffer rejected.
    #[must_use]
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// More notices were queued than fit; the rest come in the next stages.
    #[must_use]
    pub const fn more_queued(&self) -> bool {
        self.more_queued
    }
}

/// Entities removed since the previous stage by anything but this module.
/// The host rewrites the list before every stage, so each one is reported
/// once. A module's own `despawn` is never reported.
#[must_use]
pub fn despawned() -> Despawned {
    NOTICES.with_borrow(|notices| {
        let count = (notices.count as usize).min(DESPAWN_NOTICE_CAPACITY);
        Despawned {
            entities: notices
                .handles
                .iter()
                .take(count)
                .map(|handle| Entity::from_handle(*handle))
                .collect(),
            more_queued: notices.overflow != 0,
        }
    })
}

/// stands in for the host writing notices, in tests
#[cfg(test)]
pub fn write(notices: &DespawnNotices) {
    NOTICES.with_borrow_mut(|n| *n = *notices);
}

// Name matches `terobit_v1_abi::endpoints::DESPAWN_NOTICES_PTR_ENDPOINT`.
/// where the despawn notices live in guest memory; called by the host
#[unsafe(no_mangle)]
pub extern "C" fn _terobit_v1_despawn_notices_ptr() -> i32 {
    NOTICES.with(|notices| notices.as_ptr() as i32)
}

#[cfg(test)]
mod tests {
    use terobit_v1_abi::handles::Handle;

    use super::*;

    #[test]
    fn despawned_reads_the_valid_handles() {
        let mut notices = DespawnNotices::EMPTY;
        notices.count = 2;
        notices.overflow = 1;
        notices.handles[0] = Handle {
            slot: 4,
            generation: 1,
        };
        notices.handles[1] = Handle {
            slot: 9,
            generation: 0,
        };
        notices.handles[2] = Handle {
            slot: 77,
            generation: 77,
        };
        write(&notices);

        let despawned = despawned();
        assert_eq!(despawned.entities().len(), 2);
        assert_eq!(
            (
                despawned.entities()[0].slot(),
                despawned.entities()[0].generation()
            ),
            (4, 1)
        );
        assert_eq!(despawned.entities()[1].slot(), 9);
        assert!(despawned.more_queued());
        write(&DespawnNotices::EMPTY);
    }

    #[test]
    fn a_scribbled_count_is_clamped() {
        for count in [crate::abi::u32_of(DESPAWN_NOTICE_CAPACITY) + 1, u32::MAX] {
            let mut notices = DespawnNotices::EMPTY;
            notices.count = count;
            notices.overflow = 0xffff_ffff;
            write(&notices);
            let despawned = despawned();
            assert_eq!(despawned.entities().len(), DESPAWN_NOTICE_CAPACITY);
            assert!(despawned.more_queued());
        }
        write(&DespawnNotices::EMPTY);
        assert_eq!(despawned(), Despawned::default());
    }
}
