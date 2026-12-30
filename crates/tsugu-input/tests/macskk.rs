//! Independent semantic replays. See docs/macskk.md for upstream method names,
//! mode and event mappings, and the boundaries of the comparison.
use tsugu_input::Key::{Char, Enter, Escape, Space, Up};
use tsugu_input::{Dictionary, Engine, Key, Mode, Session};

fn fresh() -> Session {
    let mut dictionary = Dictionary::empty();
    dictionary.import_skk("くも /雲/蜘蛛/\nすm /住/済/\nうたu /歌/");
    Session::new(Engine::Skk, dictionary)
}

fn step(s: &mut Session, key: Key, mark: &str, commit: &str) {
    let out = s.handle(key);
    assert!(out.handled, "{key:?}");
    assert_eq!(out.preedit, mark, "{key:?}");
    assert_eq!(out.cursor_utf16, mark.encode_utf16().count());
    assert_eq!(out.commit, commit, "{key:?}");
    if !mark.starts_with('▼') {
        assert!(out.candidates.is_empty());
    }
}

fn compose(s: &mut Session, raw: &str, expected: &str) {
    let mut keys = raw.chars().peekable();
    while let Some(c) = keys.next() {
        if keys.peek().is_none() {
            step(s, Char(c), expected, "");
        } else {
            let out = s.handle(Char(c));
            assert!(out.handled && out.commit.is_empty());
        }
    }
}

#[test]
fn pending_n_space_is_one_commit_and_idle_space_passes_through() {
    let mut s = fresh();
    step(&mut s, Char('m'), "m", "");
    step(&mut s, Char('o'), "", "も");
    for (mode, committed) in [(Mode::Hiragana, "ん "), (Mode::Katakana, "ン ")] {
        step(&mut s, Key::Mode(mode), "", "");
        step(&mut s, Char('n'), "n", "");
        step(&mut s, Space, "", committed);
        assert!(!s.handle(Space).handled);
        assert_eq!(s.flush(), "");
    }
}

#[test]
fn pending_n_is_resolved_in_the_previous_mode() {
    let mut s = fresh();
    for (to, expected) in [(Mode::Katakana, "ん"), (Mode::Hiragana, "ン")] {
        step(&mut s, Char('n'), "n", "");
        step(&mut s, Char('q'), "", expected);
        assert_eq!(s.mode(), to);
    }
}

#[test]
fn selecting_previous_then_cancelling_recovers_the_reading() {
    let mut s = fresh();
    compose(&mut s, "Kumo", "▽くも");
    step(&mut s, Space, "▼雲", "");
    for previous in [Up, Char('x')] {
        step(&mut s, Space, "▼蜘蛛", "");
        step(&mut s, previous, "▼雲", "");
    }
    step(&mut s, Space, "▼蜘蛛", "");
    step(&mut s, Escape, "▽くも", "");
    step(&mut s, Space, "▼雲", "");
    step(&mut s, Enter, "", "雲");
}

#[test]
fn exhausted_candidates_start_registration_without_committing() {
    let mut s = fresh();
    compose(&mut s, "Kumo", "▽くも");
    step(&mut s, Space, "▼雲", "");
    step(&mut s, Space, "▼蜘蛛", "");
    step(&mut s, Space, "[くも]", "");
    assert!(s.take_registration().is_none());
}

#[test]
fn cancel_incomplete_okuri_keeps_the_stem_for_retry() {
    let mut s = fresh();
    compose(&mut s, "SuM", "▽すm");
    step(&mut s, Escape, "▽す", "");
    compose(&mut s, "Mu", "▼住む");
    step(&mut s, Space, "▼済む", "");
    step(&mut s, Enter, "", "済む");
    compose(&mut s, "SuM", "▽すm");
    step(&mut s, Escape, "▽す", "");
    step(&mut s, Escape, "", "");
}

#[test]
fn cancel_complete_okuri_keeps_the_entire_reading() {
    let mut s = fresh();
    compose(&mut s, "UtaU", "▼歌う");
    step(&mut s, Escape, "▽うたう", "");
    step(&mut s, Escape, "", "");
    compose(&mut s, "NaraU", "[ならu]");
    step(&mut s, Escape, "▽ならう", "");
    assert!(s.take_registration().is_none());
}

#[test]
fn empty_registration_enter_is_a_cancel_and_does_not_leak_to_the_host() {
    let mut s = fresh();
    compose(&mut s, "Mizu", "▽みず");
    step(&mut s, Space, "[みず]", "");
    step(&mut s, Enter, "▽みず", "");
    assert!(s.take_registration().is_none());
    step(&mut s, Space, "[みず]", "");
    compose(&mut s, "a", "[みず]あ");
    step(&mut s, Escape, "▽みず", "");
    assert!(s.take_registration().is_none());
}

#[test]
fn registering_stem_commits_okuri_once() {
    let mut s = fresh();
    compose(&mut s, "OdoRu", "[おどr]");
    step(&mut s, Char('踊'), "[おどr]踊", "");
    step(&mut s, Enter, "", "踊る");
    assert_eq!(s.take_registration(), Some(("おどr".into(), "踊".into())));
    assert!(s.take_registration().is_none());
    compose(&mut s, "OdoRu", "▼踊る");
    step(&mut s, Enter, "", "踊る");
}

#[test]
fn double_n_space_resolves_the_same_nasal_once() {
    for (mode, expected) in [(Mode::Hiragana, "ん "), (Mode::Katakana, "ン ")] {
        let mut s = fresh();
        step(&mut s, Key::Mode(mode), "", "");
        compose(&mut s, "nn", expected.trim());
        step(&mut s, Space, "", expected);
        assert!(s.flush().is_empty());
    }
}

#[test]
fn late_shift_does_not_commit_an_unfinished_initial() {
    for (keys, reading) in [("sU", "す"), ("shI", "し"), ("kYa", "きゃ")] {
        let mut s = fresh();
        compose(&mut s, keys, &format!("▽{reading}"));
        step(&mut s, Enter, "", reading);
        assert!(s.flush().is_empty());
    }
}

#[test]
fn late_shift_moves_the_unresolved_okuri_consonant_only() {
    let mut s = fresh();
    for (keys, expected) in [("SumU", "住む"), ("SumYa", "住みゃ"), ("SumyA", "住みゃ")] {
        compose(&mut s, keys, &format!("▼{expected}"));
        step(&mut s, Enter, "", expected);
    }
    // A resolved nasal remains attached to the stem at a Shift boundary.
    s.dictionary_mut().import_skk("よんd /読ん/\nほんi /本/");
    compose(&mut s, "YonDa", "▼読んだ");
    step(&mut s, Enter, "", "読んだ");
    compose(&mut s, "HonI", "▼本い");
    step(&mut s, Escape, "▽ほんい", "");
}

#[test]
fn mode_switch_after_conversion_commits_exactly_once() {
    let mut s = fresh();
    compose(&mut s, "SuMu", "▼住む");
    step(&mut s, Key::Mode(Mode::Katakana), "", "住む");
    step(&mut s, Char('n'), "n", "");
    step(&mut s, Key::Engine(Engine::Standard), "", "ン");
    assert_eq!(s.flush(), "");
    assert_eq!(s.take_registration(), None);
}
