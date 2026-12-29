//! One neural worker keeps slow projections off the dictionary response path.
//! Only one extra request can wait. Saturation immediately selects the dictionary.
use std::{
    sync::mpsc::{self, SyncSender},
    thread,
    time::Instant,
};

type Work = Box<dyn FnOnce() + Send>;

pub(super) struct Ranking(SyncSender<Work>);

impl Ranking {
    pub fn new() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Work>(1);
        thread::Builder::new().name("kana".into()).spawn(move || {
            for run in rx {
                run();
            }
        })?;
        Ok(Self(tx))
    }

    #[cfg(test)]
    fn until<T: Send + 'static>(
        &self,
        deadline: Instant,
        task: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        self.wait(deadline, || false, task)
    }

    pub fn wait<T: Send + 'static>(
        &self,
        deadline: Instant,
        disconnected: impl Fn() -> bool,
        task: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        if Instant::now() >= deadline || disconnected() {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .try_send(Box::new(move || {
                if Instant::now() < deadline {
                    if let Some(result) = task() {
                        let _ = tx.send(result);
                    }
                }
            }))
            .ok()?;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || disconnected() {
                return None;
            }
            let tick = remaining.min(std::time::Duration::from_millis(5));
            match rx.recv_timeout(tick) {
                Ok(value) => {
                    return (Instant::now() < deadline && !disconnected()).then_some(value)
                }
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
    fn request_thread_detects_disconnect_without_sharing_the_socket() {
        let worker = Ranking::new().unwrap();
        let connected = std::cell::Cell::new(true);
        let (release, wait) = mpsc::channel::<()>();
        let response = worker.wait(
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
            .0
            .send(Box::new(move || {
                ready.send(()).unwrap();
                wait.recv().unwrap();
            }))
            .unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let expired = Instant::now();
        assert_eq!(
            worker.until(expired, || -> Option<()> { panic!("expired work ran") }),
            None
        );
        worker.0.try_send(Box::new(|| {})).unwrap();
        assert_eq!(
            worker.until(Instant::now() + Duration::from_secs(1), || Some(2)),
            None
        );
        release.send(()).unwrap();
        let (tx, rx) = mpsc::channel();
        worker
            .0
            .send(Box::new(move || tx.send(()).unwrap()))
            .unwrap();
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
        let (tx, rx) = mpsc::channel();
        worker
            .0
            .send(Box::new(move || tx.send(()).unwrap()))
            .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            worker.until(Instant::now() + Duration::from_secs(5), || Some("fresh")),
            Some("fresh")
        );
    }
}
