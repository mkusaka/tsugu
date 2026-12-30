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
    #[cfg(any(test, feature = "appkit-probe"))]
    pub(super) fn arm(&self, revision: u64, now: Instant, out: &tsugu_input::Output) -> bool {
        self.arm_with_clock(revision, || now, out)
    }

    pub(super) fn arm_with_clock(
        &self,
        revision: u64,
        clock: impl FnOnce() -> Instant,
        out: &tsugu_input::Output,
    ) -> bool {
        // All accepted kana occupy three UTF-8 bytes and one UTF-16 unit.
        // Reject partial roman syllables and moved carets before scanning.
        if !out.commit.is_empty()
            || !out.candidates.is_empty()
            || !(9..=96).contains(&out.preedit.len())
            || out.cursor_utf16.checked_mul(3) != Some(out.preedit.len())
            || !out.preedit.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー'))
        {
            return false;
        }
        self.0.replace(Some((revision, clock()))).is_none()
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
    fn invalid_readings_never_sample_the_clock() {
        let timer = Warmup::default();
        for (text, cursor) in [
            ("にほんg", 4),
            ("にほん", 2),
            ("にほん", usize::MAX),
            ("にほん語", 4),
            ("にほ😀", 4),
            ("かき", 2),
            (
                "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむ",
                33,
            ),
        ] {
            let out = tsugu_input::Output {
                preedit: text.into(),
                cursor_utf16: cursor,
                ..Default::default()
            };
            assert!(!timer.arm_with_clock(1, || panic!("clock sampled"), &out));
        }
        let out = tsugu_input::Output {
            preedit: "こーど".into(),
            cursor_utf16: 3,
            ..Default::default()
        };
        let instant = Instant::now();
        assert!(timer.arm_with_clock(2, || instant, &out));
        assert_eq!(timer.fire(2, instant + DELAY), Action::Start);
    }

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
