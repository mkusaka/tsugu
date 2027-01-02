//! IMK shares a single panel among its main-thread controllers. A late
//! callback must never operate on a newer presentation, even by the same
//! controller. The shared owner link is weak. Only the current controller
//! may hold a snapshot, and only until its presentation is revoked.
use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

#[cfg(target_os = "macos")]
type Snapshot = objc2::rc::Retained<objc2_foundation::NSArray<objc2_foundation::NSString>>;
#[cfg(not(target_os = "macos"))]
type Snapshot = Rc<()>;

type Slot = RefCell<Option<Snapshot>>;

thread_local! {
    static ACTIVATION: Cell<u64> = const { Cell::new(0) };
    static LATEST: Cell<Option<NonZeroU64>> = const { Cell::new(None) };
    static OWNER: RefCell<Weak<Slot>> = const { RefCell::new(Weak::new()) };
}

/// A pending completion or initial read has no ticket of its own.
/// Dismissing the panel does not invalidate the generation, but any
/// subsequent presentation does, even if it is immediately released.
pub(super) struct Generation(Option<NonZeroU64>, u64);

impl Generation {
    // A second window in the same application may have identical text,
    // caret and geometry, without ever claiming a candidate panel.
    pub(super) fn activate() {
        ACTIVATION.set(ACTIVATION.get().wrapping_add(1));
    }

    pub(super) fn capture() -> Self {
        Self(LATEST.get(), ACTIVATION.get())
    }

    pub(super) fn still_latest(&self) -> bool {
        LATEST.get() == self.0 && ACTIVATION.get() == self.1
    }

    /// A geometry callback may itself transfer ownership. Only a matching
    /// anchor from the same presentation can authorize a subsequent read.
    pub(super) fn validate(self, valid: impl FnOnce() -> bool) -> Option<Self> {
        self.read(valid)?.then_some(self)
    }

    pub(super) fn read<T>(&self, read: impl FnOnce() -> T) -> Option<T> {
        if !self.still_latest() {
            return None;
        }
        let value = read();
        self.still_latest().then_some(value)
    }
}

#[derive(Default)]
pub(super) struct Presentation {
    ticket: Cell<Option<NonZeroU64>>,
    activation: Cell<u64>,
    snapshot: Rc<Slot>,
}

impl Presentation {
    pub(super) fn claim(&self) -> NonZeroU64 {
        if let Some(previous) = OWNER.replace(Rc::downgrade(&self.snapshot)).upgrade() {
            previous.take();
        }
        LATEST.with(|latest| {
            let next = latest
                .get()
                .and_then(|n| n.checked_add(1))
                .unwrap_or(NonZeroU64::MIN);
            latest.set(Some(next));
            self.ticket.set(Some(next));
            self.activation.set(ACTIVATION.get());
            next
        })
    }

    pub(super) fn current(&self) -> Option<NonZeroU64> {
        self.ticket.get().filter(|&id| LATEST.get() == Some(id))
    }

    /// IMK text and bundle queries may reenter this controller or hand
    /// the panel to another document before returning a value.
    pub(super) fn read_current<T>(&self, read: impl FnOnce() -> T) -> Option<(NonZeroU64, T)> {
        let ticket = self.current()?;
        let value = read();
        (self.current() == Some(ticket)).then_some((ticket, value))
    }

    pub(super) fn acceptance(&self) -> Option<Generation> {
        let ticket = Generation(Some(self.current()?), self.activation.get());
        ticket.still_latest().then_some(ticket)
    }

    /// IMK may ask repeatedly during updateCandidates and show. Bridge the
    /// strings once per ticket and retain only the immutable Foundation array.
    pub(super) fn snapshot(
        &self,
        secure: bool,
        build: impl FnOnce() -> Snapshot,
    ) -> Option<Snapshot> {
        if secure {
            self.snapshot.take();
            return None;
        }
        let ticket = self.current()?;
        if let Some(array) = self.snapshot.borrow().as_ref() {
            return Some(array.clone());
        }
        let array = build();
        if self.current() != Some(ticket) {
            return None;
        }
        self.snapshot.replace(Some(array.clone()));
        Some(array)
    }

    /// Only the current presenter may hide the panel. Former owners do
    /// not regain it when a subsequent presentation is cleared.
    pub(super) fn release(&self) -> bool {
        let Some(ticket) = self.ticket.take() else {
            return false;
        };
        self.snapshot.take();
        LATEST.get() == Some(ticket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        #[cfg(target_os = "macos")]
        {
            objc2_foundation::NSArray::from_retained_slice(&[objc2_foundation::NSString::from_str(
                "雲",
            )])
        }
        #[cfg(not(target_os = "macos"))]
        {
            Rc::new(())
        }
    }

    #[test]
    fn another_activation_invalidates_pending_inline_and_tab_even_without_a_new_panel() {
        let first = Presentation::default();
        first.claim();
        let pending = Generation::capture();
        let tab = first.acceptance().unwrap();
        Generation::activate();
        assert!(pending.read(|| panic!("stale read")).is_none());
        assert!(tab.validate(|| panic!("stale anchor")).is_none());
        assert!(first.acceptance().is_none());
        // The previous presenter can still remove its own panel.
        assert!(first.release());
        first.claim();
        assert!(first.acceptance().is_some());
        assert!(Generation::capture()
            .validate(|| {
                Generation::activate();
                true
            })
            .is_none());
        assert!(first.acceptance().is_none());
    }

    #[test]
    fn inline_acceptance_rechecks_geometry_and_ownership_between_timer_ticks() {
        let other = Presentation::default();
        let ticket = Generation::capture().validate(|| true).unwrap();
        assert!(Generation::capture().validate(|| false).is_none());
        assert!(Generation::capture()
            .validate(|| {
                other.claim();
                assert!(other.release());
                true
            })
            .is_none());
        assert!(ticket.validate(|| panic!("stale geometry query")).is_none());
        assert!(Generation::capture().validate(|| true).is_some());
    }

    #[test]
    fn superseded_request_must_not_query_the_client_again() {
        let pending = Generation::capture();
        assert_eq!(pending.read(|| "same"), Some("same"));
        let other = Presentation::default();
        other.claim();
        assert!(pending.read(|| panic!("stale query")).is_none());
        assert!(other.release());
        assert!(!pending.still_latest());
        let fresh = Generation::capture();
        assert_eq!(fresh.read(|| "same"), Some("same"));
    }

    #[test]
    fn initial_read_cannot_supersede_a_nested_presentation() {
        let other = Presentation::default();
        assert_eq!(Generation::capture().read(|| 1), Some(1));
        assert!(Generation::capture().read(|| other.claim()).is_none());
        assert!(other.current().is_some());
        assert!(Generation::capture()
            .read(|| {
                other.claim();
                assert!(other.release());
            })
            .is_none());
        assert_eq!(Generation::capture().read(|| 2), Some(2));
    }

    #[test]
    fn repeated_callbacks_build_once_per_ticket_and_drop_on_transfer() {
        let a = Presentation::default();
        let b = Presentation::default();
        let bridges = Cell::new(0);
        let build = || {
            bridges.set(bridges.get() + 1);
            sample()
        };
        assert!(a.snapshot(false, build).is_none());
        for expected in 1..=2 {
            a.claim();
            for _ in 0..4096 {
                assert!(a.snapshot(false, build).is_some());
            }
            assert_eq!(bridges.get(), expected);
        }
        b.claim();
        assert!(a.snapshot.borrow().is_none());
        assert!(a.snapshot(false, build).is_none());
        assert!(b.snapshot(false, build).is_some());
        assert!(!a.release());
        assert!(b.snapshot.borrow().is_some());
        assert!(b.snapshot(true, build).is_none());
        assert!(b.snapshot.borrow().is_none());
        assert!(b.snapshot(false, build).is_some());
        assert_eq!(bridges.get(), 4);
        assert!(b.release());
        assert!(b.snapshot.borrow().is_none());
    }

    #[test]
    fn a_client_query_cannot_cross_panel_ownership_or_a_newer_list() {
        let a = Presentation::default();
        let b = Presentation::default();
        let ticket = a.claim();
        assert_eq!(a.read_current(|| "京"), Some((ticket, "京")));
        // Same controller, changed selection while querying the client.
        assert!(a
            .read_current(|| {
                a.claim();
                "京"
            })
            .is_none());
        // A different controller can take ownership in the same app.
        assert!(a
            .read_current(|| {
                b.claim();
                "same.app"
            })
            .is_none());
        assert!(a.read_current(|| panic!("queried stale client")).is_none());
        assert!(b.read_current(|| b.release()).is_none());
    }

    #[test]
    fn reentrant_build_never_populates_a_new_ticket() {
        let owner = Presentation::default();
        owner.claim();
        let stale = owner.snapshot(false, || {
            owner.claim();
            sample()
        });
        assert!(stale.is_none());
        assert!(owner.snapshot.borrow().is_none());
        assert!(owner.snapshot(false, sample).is_some());
        let weak = Rc::downgrade(&owner.snapshot);
        drop(owner);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn tab_may_hide_its_panel_but_must_not_cross_another_presentation() {
        let a = Presentation::default();
        let b = Presentation::default();
        assert!(a.acceptance().is_none());
        a.claim();
        let tab = a.acceptance().unwrap();
        assert!(a.release());
        assert!(tab.still_latest());
        assert!(a.acceptance().is_none());
        a.claim();
        assert!(!tab.still_latest());
        let new_tab = a.acceptance().unwrap();
        b.claim();
        assert!(a.acceptance().is_none());
        assert!(b.release());
        assert!(!new_tab.still_latest());
        assert!(a.acceptance().is_none());
    }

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
