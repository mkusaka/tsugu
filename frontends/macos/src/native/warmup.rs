//! Coalesce a burst into one idle callback. No reading or app identity is
//! stored in the timer. Dispatch and focus loss advance the revision.
use std::cell::Cell;
use std::time::{Duration, Instant};

pub(super) const DELAY: Duration = Duration::from_millis(90);

#[derive(Default)]
pub(super) struct Warmup(Cell<Option<(u64, Instant)>>);

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Stop,
    Wait(Duration),
    Start,
}

impl Warmup {
    pub(super) fn arm(&self, revision: u64, now: Instant, out: &tsugu_input::Output) -> bool {
        if !out.commit.is_empty()
            || !out.candidates.is_empty()
            || !(9..=96).contains(&out.preedit.len())
            || !out.preedit.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー'))
            || out.cursor_utf16 != out.preedit.chars().count()
        {
            return false;
        }
        self.0.replace(Some((revision, now))).is_none()
    }

    pub(super) fn fire(&self, revision: u64, now: Instant) -> Action {
        let Some((expected, start)) = self.0.take() else {
            return Action::Stop;
        };
        let elapsed = now.saturating_duration_since(start);
        if revision != expected || elapsed > Duration::from_millis(300) {
            return Action::Stop;
        }
        if elapsed < DELAY {
            self.0.set(Some((expected, start)));
            return Action::Wait(DELAY - elapsed);
        }
        Action::Start
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsugu_input::{Key, Session};

    #[test]
    fn typing_coalesces_and_invalidations_never_start_work() {
        let timer = Warmup::default();
        let now = Instant::now();
        let mut session = Session::default();
        for c in "niho".chars() {
            assert!(!timer.arm(1, now, &session.handle(Key::Char(c))));
        }
        let mut out = "ngo"
            .chars()
            .map(|c| session.handle(Key::Char(c)))
            .last()
            .unwrap();
        assert!(timer.arm(2, now, &out));
        let pause = Duration::from_millis(35);
        assert!(!timer.arm(3, now + pause, &out));
        assert_eq!(timer.fire(3, now + DELAY), Action::Wait(pause));
        assert_eq!(timer.fire(3, now + DELAY + pause), Action::Start);
        assert_eq!(timer.fire(3, now + DELAY + pause), Action::Stop);
        assert!(timer.arm(4, now, &out));
        assert_eq!(timer.fire(5, now + DELAY), Action::Stop);
        assert!(timer.arm(6, now, &out));
        assert_eq!(timer.fire(6, now + Duration::from_secs(1)), Action::Stop);
        out.cursor_utf16 -= 1;
        assert!(!timer.arm(7, now, &out));
        assert!(!timer.arm(8, now, &session.handle(Key::Char('k'))));
        assert!(!timer.arm(9, now, &session.handle(Key::Space)));
    }
}
