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

    pub fn until<T: Send + 'static>(
        &self,
        deadline: Instant,
        task: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T> {
        if Instant::now() >= deadline {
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
        let result = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()?;
        (Instant::now() < deadline).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn blocked_projection_and_full_queue_do_not_hold_up_dictionary() {
        let worker = Ranking::new().unwrap();
        let (release, wait) = mpsc::channel();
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
        let (release, wait) = mpsc::channel();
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
