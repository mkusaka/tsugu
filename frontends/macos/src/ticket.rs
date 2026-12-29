//! Single-use handoff from worker to the current controller generation.
#[cfg(test)]
use loom::sync::atomic::{AtomicU8, Ordering};
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

const QUEUED: u8 = 0;
const READY: u8 = 1;
const CLOSED: u8 = 2;

#[derive(Default)]
pub(crate) struct Ticket(AtomicU8);

impl Ticket {
    pub(crate) fn active(&self) -> bool {
        self.0.load(Ordering::Acquire) == QUEUED
    }
    pub(crate) fn publish(&self) -> bool {
        self.0
            .compare_exchange(QUEUED, READY, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(crate) fn consume(&self) -> bool {
        self.0
            .compare_exchange(READY, CLOSED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(crate) fn cancel(&self) {
        self.0.swap(CLOSED, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom::{sync::Arc, thread};
    #[test]
    fn cancellation_is_terminal_even_during_publication() {
        loom::model(|| {
            let ticket = Arc::new(Ticket::default());
            let worker = ticket.clone();
            let handle = thread::spawn(move || {
                if worker.active() {
                    worker.publish();
                }
            });
            ticket.cancel();
            handle.join().unwrap();
            assert!(!ticket.active());
            assert!(!ticket.publish());
            assert!(!ticket.consume());
        })
    }
    #[test]
    fn callback_cannot_commit_the_same_reply_twice() {
        loom::model(|| {
            let ticket = Arc::new(Ticket::default());
            assert!(ticket.publish());
            let callback = ticket.clone();
            let handle = thread::spawn(move || callback.consume());
            let first = ticket.consume();
            assert_ne!(first, handle.join().unwrap());
        })
    }
}
