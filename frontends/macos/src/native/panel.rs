//! IMK shares a single panel among its main-thread controllers. A late
//! callback must never operate on a newer presentation, even by the same
//! controller. Keep only a counter here, never a client or its candidates.
use std::cell::Cell;
use std::num::NonZeroU64;

thread_local! {
    static LATEST: Cell<Option<NonZeroU64>> = const { Cell::new(None) };
}

#[derive(Default)]
pub(super) struct Presentation(Cell<Option<NonZeroU64>>);

impl Presentation {
    pub(super) fn claim(&self) -> NonZeroU64 {
        LATEST.with(|latest| {
            let next = latest
                .get()
                .and_then(|n| n.checked_add(1))
                .unwrap_or(NonZeroU64::MIN);
            latest.set(Some(next));
            self.0.set(Some(next));
            next
        })
    }

    pub(super) fn current(&self) -> Option<NonZeroU64> {
        self.0.get().filter(|&id| LATEST.get() == Some(id))
    }

    /// Only the current presenter may hide the panel. Former owners do
    /// not regain it when a subsequent presentation is cleared.
    pub(super) fn release(&self) -> bool {
        self.0.take().is_some_and(|id| LATEST.get() == Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_cleanup_does_not_hide_another_clients_candidates() {
        let old = Presentation::default();
        let new = Presentation::default();
        assert!(!old.release());
        old.claim();
        let active = new.claim();
        assert_eq!(old.current(), None);
        assert!(!old.release());
        assert_eq!(new.current(), Some(active));
        assert!(new.release());
        assert!(!new.release());
    }

    #[test]
    fn nested_updates_invalidate_callbacks_without_reviving_old_panels() {
        let first = Presentation::default();
        let second = Presentation::default();
        let outer = first.claim();
        let inner = first.claim();
        assert_ne!(outer, inner);
        assert_eq!(first.current(), Some(inner));
        second.claim();
        assert!(second.release());
        assert_eq!(first.current(), None);
        assert!(!first.release());
        assert_ne!(first.claim(), inner);
        assert!(first.release());
    }
}
