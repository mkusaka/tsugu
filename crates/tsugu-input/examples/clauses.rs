//! Measure sentence choices and edit points on fixed synthetic kana fixtures.
use std::collections::{BTreeMap, HashSet};
use tsugu_input::{utf16_to_byte, Dictionary, Engine, Key, Session};

const FIXTURES: &str = include_str!("../tests/clauses.tsv");

#[derive(Default, Debug)]
struct Score {
    sentences: usize,
    first: usize,
    top8: usize,
    requested: usize,
    reachable: usize,
    exact_prefix: usize,
    exact_after_resize: usize,
    exact_after_selection: usize,
}

impl Score {
    fn replay(&mut self, d: &Dictionary, keys: &str, spelling: &str) {
        let reading = keys.replace('|', "");
        let reference = spelling.replace('|', "");
        let mut s = Session::new(Engine::Standard, d.clone());
        for c in reading.chars() {
            s.handle(Key::Char(c));
        }
        let out = s.handle(Key::Space);
        self.sentences += 1;
        self.first += usize::from(out.preedit == reference);
        let selected = out.candidates.iter().take(8).position(|v| *v == reference);
        self.top8 += usize::from(selected.is_some());
        let default = replay_cuts(d, keys, spelling, 0);
        self.requested += default.requested;
        self.reachable += default.reachable;
        self.exact_prefix += default.exact_prefix;
        self.exact_after_resize += default.exact_after_resize;
        if let Some(index) = selected {
            let chosen = if index == 0 {
                default
            } else {
                replay_cuts(d, keys, spelling, index)
            };
            self.exact_after_selection += chosen.exact_after_resize;
        }
    }

    fn print(&self, label: &str) {
        println!(
            "{label} sentences={} first={} top8={} cuts={} reachable={} exact_prefix={} exact_after_resize={} exact_after_selection={}",
            self.sentences, self.first, self.top8, self.requested, self.reachable, self.exact_prefix, self.exact_after_resize, self.exact_after_selection
        );
    }
}

fn replay_cuts(d: &Dictionary, keys: &str, spelling: &str, index: usize) -> Score {
    let reading = keys.replace('|', "");
    let mut score = Score::default();
    let compose = || {
        let mut session = Session::new(Engine::Standard, d.clone());
        for c in reading.chars() {
            session.handle(Key::Char(c));
        }
        let mut out = session.handle(Key::Space);
        for _ in 0..index {
            out = session.handle(Key::Space);
        }
        assert_eq!(out.selected, index);
        (session, out)
    };
    let (mut s, out) = compose();
    // Right first focuses segment zero. Accumulate active readings so a
    // homophone or a repeated segment cannot shift the requested cut.
    let mut ends = Vec::new();
    let mut consumed = 0;
    while consumed < reading.len() {
        let focused = s.handle(Key::Right);
        assert_eq!(focused.preedit, out.preedit);
        let part = s.reading();
        assert!(!part.is_empty() && reading[consumed..].starts_with(&part));
        consumed += part.len();
        ends.push(consumed);
    }
    assert_eq!(s.handle(Key::Enter).commit, out.preedit);

    let mut cut = 0;
    let mut prefix = String::new();
    for (part, surface) in keys.split('|').zip(spelling.split('|')) {
        cut += part.len();
        prefix.push_str(surface);
        if cut == reading.len() {
            break;
        }
        score.requested += 1;
        // Replay a real partial commit. If the target is inside a
        // segment, move to the next end and shrink to the target.
        let segment = ends.partition_point(|&end| end < cut);
        let (mut trial, mut focused) = compose();
        for _ in 0..=segment {
            focused = trial.handle(Key::Right);
        }
        let mut end = ends[segment];
        while end > cut {
            let previous = trial.reading().len();
            focused = trial.handle(Key::Shrink);
            let next = trial.reading().len();
            assert!(next < previous);
            end -= previous - next;
        }
        assert_eq!(end, cut);
        let pos = utf16_to_byte(&focused.preedit, focused.cursor_utf16).unwrap();
        let partial = trial.handle(Key::CommitSegment);
        assert_eq!(partial.commit, &focused.preedit[..pos]);
        assert_eq!(trial.reading(), &reading[cut..]);
        score.exact_after_resize += usize::from(partial.commit == prefix);
        if ends[segment] == cut {
            score.reachable += 1;
            score.exact_prefix += usize::from(partial.commit == prefix);
        }
    }
    score
}

fn measure(d: &Dictionary) -> BTreeMap<&'static str, Score> {
    let mut results = BTreeMap::<_, Score>::new();
    let mut seen = HashSet::new();
    for line in FIXTURES.lines() {
        let (label, pair) = line.split_once('\t').unwrap();
        let (keys, spelling) = pair.split_once('\t').unwrap();
        assert!(keys.contains('|') && seen.insert(keys.replace('|', "")));
        assert_eq!(keys.matches('|').count(), spelling.matches('|').count());
        assert!([keys, spelling]
            .iter()
            .all(|s| s.split('|').all(|v| !v.is_empty() && !v.contains('\t'))));
        results.entry(label).or_default().replay(d, keys, spelling);
    }
    results
}

fn phrase_prediction(d: &Dictionary) {
    let mut s = Session::new(Engine::Standard, d.clone());
    let (mut total, mut direct, mut first, mut top8) = (0, 0, 0, 0);
    for line in include_str!("../tests/phrase_prediction.tsv").lines() {
        let (reading, expected) = line.split_once('\t').unwrap();
        total += 1;
        let whole = d.predict(reading, 16);
        direct += usize::from(whole.first().is_some_and(|s| s == expected));
        for c in reading.chars() {
            s.handle(Key::Char(c));
        }
        let out = s.handle(Key::Tab);
        assert!(out.candidates.starts_with(&whole));
        first += usize::from(out.preedit == expected);
        if let Some(i) = out.candidates.iter().take(8).position(|s| s == expected) {
            top8 += 1;
            assert_eq!(s.handle(Key::Select(i)).commit, expected);
        } else {
            assert_eq!(s.handle(Key::Escape).preedit, reading);
            assert_eq!(s.flush(), reading);
        }
    }
    println!("tab rows={total} whole_prefix_first={direct} first={first} top8={top8}");
}

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .expect("compiled dictionary required");
    let dictionary = Dictionary::open(path)?;
    for (label, score) in measure(&dictionary) {
        score.print(label);
    }
    phrase_prediction(&dictionary);
    Ok(())
}

#[test]
fn fixture_shape_and_focus_are_stable() {
    let result = measure(&Dictionary::default());
    assert_eq!(
        result.keys().copied().collect::<Vec<_>>(),
        ["daily", "technical", "work"]
    );
    assert!(result.values().all(|score| score.sentences == 16));
    assert_eq!(result.values().map(|s| s.requested).sum::<usize>(), 91);
}

#[test]
fn editing_a_later_word_counts_the_whole_committable_prefix() {
    let mut d = Dictionary::empty();
    d.insert("きょう", "今日", 1);
    d.insert("きょう", "京", 2);
    d.insert("あめ", "雨", 1);
    let mut score = Score::default();
    score.replay(&d, "きょう|あめ", "京|雨");
    assert_eq!((score.first, score.top8), (0, 1));
    assert_eq!(score.exact_after_selection, 1);
    assert_eq!(
        (score.requested, score.reachable, score.exact_prefix),
        (1, 1, 0)
    );
}

#[test]
fn reaching_a_cut_by_resizing_is_separate_from_direct_navigation() {
    let mut d = Dictionary::empty();
    d.insert("きょうあめ", "今日雨", 1);
    d.insert("きょう", "今日", 2);
    d.insert("あめ", "雨", 3);
    let mut score = Score::default();
    score.replay(&d, "きょう|あめ", "今日|雨");
    assert_eq!(
        (score.requested, score.reachable, score.exact_after_resize),
        (1, 0, 1)
    );
}
