//! One neural worker with one waiting interactive conversion and one
//! replaceable background offer. The dictionary thread never waits for space.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::Instant,
};

type Work = Box<dyn FnOnce() + Send>;

/// A generation has a distinct identity, even across reset and unload.
#[derive(Clone)]
pub(super) struct Ticket(Arc<AtomicBool>);

impl Ticket {
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Default)]
struct Queue {
    current: Option<Ticket>,
    running_offer: Option<Ticket>,
    interactive: Option<Work>,
    background: Option<Work>,
}

impl Queue {
    // Invalidate both running and queued offers. The caller drops any
    // displaced job outside the mutex, as it may own the last model handle.
    fn rotate(&mut self, next: Option<Ticket>) -> Option<Work> {
        if let Some(ticket) = self.current.take() {
            ticket.0.store(true, Ordering::Release);
        }
        self.current = next;
        self.background.take()
    }

    fn next(&mut self) -> Option<Work> {
        self.running_offer = None;
        if let Some(job) = self.interactive.take() {
            return Some(job);
        }
        let job = self.background.take()?;
        self.running_offer = self.current.clone();
        Some(job)
    }
}

pub(super) struct Ranking {
    queue: Arc<Mutex<Queue>>,
    wake: SyncSender<()>,
}

impl Ranking {
    pub fn new() -> std::io::Result<Self> {
        let queue = Arc::new(Mutex::new(Queue::default()));
        let worker = queue.clone();
        let (wake, rx) = mpsc::sync_channel(1);
        thread::Builder::new().name("kana".into()).spawn(move || {
            for () in rx {
                loop {
                    let job = worker.lock().unwrap().next();
                    let Some(run) = job else { break };
                    // The queue lock is released and the job owns its reply sender.
                    // Unwinding drops that sender, so only this request falls back.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
                }
            }
        })?;
        Ok(Self { queue, wake })
    }

    pub fn background(&self) -> Ticket {
        let ticket = Ticket(Arc::default());
        let displaced = self.queue.lock().unwrap().rotate(Some(ticket.clone()));
        drop(displaced);
        ticket
    }

    pub fn interrupt(&self) {
        let displaced = self.queue.lock().unwrap().rotate(None);
        drop(displaced);
    }

    fn enqueue(&self, ticket: Option<&Ticket>, job: Work) -> Option<()> {
        let mut queue = self.queue.lock().unwrap();
        let slot = if let Some(ticket) = ticket {
            // A slow requester may arrive after its replacement, including
            // after another scope has already submitted its own job.
            if ticket.cancelled() || !Arc::ptr_eq(&queue.current.as_ref()?.0, &ticket.0) {
                return None;
            }
            &mut queue.background
        } else {
            // An offer can start between interrupt() and finishing the
            // dictionary lookup. Stop that job without dropping a waiting
            // offer from a newer generation.
            if let Some(active) = &queue.running_offer {
                active.0.store(true, Ordering::Release);
            }
            &mut queue.interactive
        };
        if slot.is_some() {
            return None;
        }
        // The worker must take this lock before inspecting either slot.
        // An existing wakeup already guarantees both slots will be drained.
        if matches!(
            self.wake.try_send(()),
            Err(mpsc::TrySendError::Disconnected(_))
        ) {
            return None;
        }
        *slot = Some(job);
        Some(())
    }

    #[cfg(test)]
    fn until<T: Send + 'static>(
        &self,
        deadline: Instant,
        task: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        self.wait(None, deadline, || false, task)
    }

    pub fn wait<T: Send + 'static>(
        &self,
        ticket: Option<&Ticket>,
        deadline: Instant,
        disconnected: impl Fn() -> bool,
        task: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        let stopped = || disconnected() || ticket.is_some_and(Ticket::cancelled);
        if stopped() || Instant::now() >= deadline {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let active = ticket.cloned();
        self.enqueue(
            ticket,
            Box::new(move || {
                if Instant::now() < deadline && !active.as_ref().is_some_and(Ticket::cancelled) {
                    if let Some(result) = task() {
                        let _ = tx.send(result);
                    }
                }
            }),
        )?;
        loop {
            // Checking the peer can itself consume the remaining budget.
            // Sample the clock after it, including before publishing a reply.
            if stopped() {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let tick = remaining.min(std::time::Duration::from_millis(5));
            match rx.recv_timeout(tick) {
                Ok(value) => return (!stopped() && Instant::now() < deadline).then_some(value),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn recover_after_failed_inference_job() {
        let worker = Ranking::new().unwrap();
        let deadline = || Instant::now() + Duration::from_secs(5);
        let offer = worker.background();
        let result: Option<String> = worker.wait(
            Some(&offer),
            deadline(),
            || false,
            || panic!("synthetic inference failure"),
        );
        assert!(result.is_none());
        assert_eq!(worker.until(deadline(), || Some(42)), Some(42));
        let next = worker.background();
        assert_eq!(
            worker.wait(Some(&next), deadline(), || false, || Some(7)),
            Some(7)
        );
    }

    #[test]
    fn final_connection_check_cannot_publish_after_deadline() {
        let worker = Ranking::new().unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let checks = std::cell::Cell::new(0);
        let response = worker.wait(
            None,
            deadline,
            || {
                checks.set(checks.get() + 1);
                if checks.get() == 3 {
                    // Simulate a request thread descheduled during the
                    // final socket check after the worker has replied.
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
                false
            },
            || Some("late"),
        );
        assert_eq!(response, None);
    }

    #[test]
    fn request_thread_detects_disconnect_without_sharing_the_socket() {
        let worker = Ranking::new().unwrap();
        let connected = std::cell::Cell::new(true);
        let (release, wait) = mpsc::channel::<()>();
        let response = worker.wait(
            None,
            Instant::now() + Duration::from_secs(2),
            || !connected.replace(false),
            move || {
                let _ = wait.recv();
                Some("late")
            },
        );
        assert_eq!(response, None);
        drop(release);
    }

    #[test]
    fn blocked_projection_and_full_queue_do_not_hold_up_dictionary() {
        let worker = Ranking::new().unwrap();
        let (release, wait) = mpsc::channel::<()>();
        let (ready, started) = mpsc::channel();
        worker
            .enqueue(
                None,
                Box::new(move || {
                    ready.send(()).unwrap();
                    wait.recv().unwrap();
                }),
            )
            .unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let expired = Instant::now();
        assert_eq!(
            worker.until(expired, || -> Option<()> { panic!("expired work ran") }),
            None
        );
        let (tx, rx) = mpsc::channel();
        worker
            .enqueue(None, Box::new(move || tx.send(()).unwrap()))
            .unwrap();
        assert_eq!(
            worker.until(Instant::now() + Duration::from_secs(1), || Some(2)),
            None
        );
        release.send(()).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            worker.until(Instant::now() + Duration::from_secs(5), || Some(3)),
            Some(3)
        );
    }

    #[test]
    fn a_late_result_cannot_reach_the_next_request() {
        let worker = Ranking::new().unwrap();
        let (release, wait) = mpsc::channel::<()>();
        let response = worker.until(Instant::now() + Duration::from_millis(10), move || {
            let _ = wait.recv();
            Some("stale")
        });
        assert_eq!(response, None);
        let _ = release.send(());
        // The expired job may still be queued on a heavily loaded host.
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.queue.lock().unwrap().interactive.is_some() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert_eq!(
            worker.until(Instant::now() + Duration::from_secs(5), || Some("fresh")),
            Some("fresh")
        );
    }

    #[test]
    fn concurrent_generations_leave_one_live_ticket_until_reset() {
        let ranking = Ranking::new().unwrap();
        let start = std::sync::Barrier::new(8);
        let tickets = thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        ranking.background()
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(tickets.iter().filter(|t| !t.cancelled()).count(), 1);
        ranking.interrupt();
        let next = ranking.background();
        assert!(tickets.iter().all(Ticket::cancelled));
        assert!(!next.cancelled());
    }

    #[test]
    fn newer_offer_replaces_the_waiting_offer_without_displacing_interactive_work() {
        let ranking = Ranking::new().unwrap();
        let (entered, started) = mpsc::channel();
        let (release, block) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        ranking
            .enqueue(
                None,
                Box::new(move || {
                    entered.send(()).unwrap();
                    block.recv_timeout(timeout).unwrap();
                }),
            )
            .unwrap();
        started.recv_timeout(timeout).unwrap();

        let (tx, rx) = mpsc::channel();
        let report = |value| -> Work {
            let tx = tx.clone();
            Box::new(move || tx.send(value).unwrap())
        };
        let first = ranking.background();
        ranking.enqueue(Some(&first), report("stale")).unwrap();
        let latest = ranking.background();
        assert!(first.cancelled());
        assert!(ranking.enqueue(Some(&first), report("late")).is_none());
        ranking.enqueue(Some(&latest), report("latest")).unwrap();
        ranking.enqueue(None, report("interactive")).unwrap();
        assert!(ranking.enqueue(None, report("overflow")).is_none());
        release.send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(), "interactive");
        assert_eq!(rx.recv_timeout(timeout).unwrap(), "latest");
    }

    #[test]
    fn interactive_preempts_an_offer_started_during_dictionary_lookup() {
        let ranking = Ranking::new().unwrap();
        let timeout = Duration::from_secs(5);
        ranking.interrupt();
        let offer = ranking.background();
        let (entered, started) = mpsc::channel();
        let (release, block) = mpsc::channel();
        ranking
            .enqueue(
                Some(&offer),
                Box::new(move || {
                    entered.send(()).unwrap();
                    block.recv_timeout(timeout).unwrap();
                }),
            )
            .unwrap();
        started.recv_timeout(timeout).unwrap();
        let (tx, rx) = mpsc::channel();
        ranking
            .enqueue(None, Box::new(move || tx.send(()).unwrap()))
            .unwrap();
        assert!(offer.cancelled());
        release.send(()).unwrap();
        rx.recv_timeout(timeout).unwrap();
    }

    #[test]
    fn interrupted_running_offer_cannot_publish_even_if_it_finishes() {
        let ranking = Ranking::new().unwrap();
        let ticket = ranking.background();
        let timeout = Duration::from_secs(5);
        thread::scope(|scope| {
            let (entered, started) = mpsc::channel();
            let (release, block) = mpsc::channel();
            let worker = &ranking;
            let generation = &ticket;
            let reply = scope.spawn(move || {
                worker.wait(
                    Some(generation),
                    Instant::now() + timeout,
                    || false,
                    move || {
                        entered.send(()).unwrap();
                        block.recv_timeout(timeout).unwrap();
                        Some("stale")
                    },
                )
            });
            started.recv_timeout(timeout).unwrap();
            ranking.interrupt();
            assert!(ticket.cancelled());
            release.send(()).unwrap();
            assert_eq!(reply.join().unwrap(), None);
        });
        assert_eq!(
            ranking.until(Instant::now() + timeout, || Some("fresh")),
            Some("fresh")
        );
    }
}
