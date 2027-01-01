//! Measure candidate coverage on deterministic single-key typing errors.
use std::collections::BTreeSet;
use tsugu_input::{romanize, Dictionary, Engine, Key, Session};

fn variants(raw: &str) -> BTreeSet<String> {
    let mut trials = BTreeSet::new();
    for (i, byte) in raw.bytes().enumerate() {
        let mut trial = raw.to_owned();
        trial.remove(i);
        trials.insert(trial);
        let mut trial = raw.to_owned();
        trial.insert(i, char::from(byte));
        trials.insert(trial);
        if i + 1 < raw.len() {
            let mut pair = raw.as_bytes().to_vec();
            pair.swap(i, i + 1);
            trials.insert(String::from_utf8(pair).unwrap());
        }
    }
    trials.remove(raw);
    trials
}

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("usage: corrections MATRIX");
    let dictionary = Dictionary::open(path).unwrap();
    let mut session = Session::new(Engine::Standard, dictionary.clone());
    let (mut total, mut first, mut top8, mut panel) = (0, 0, 0, 0);
    let (mut top16, mut near) = (0, 0);
    for line in include_str!("../tests/typos.tsv").lines() {
        let (raw, expected) = line.split_once('\t').unwrap();
        assert!(raw.is_ascii());
        assert!(
            dictionary
                .exact(&romanize(raw))
                .iter()
                .any(|word| word.surface == expected),
            "missing reference entry for {raw}"
        );
        for trial in variants(raw) {
            if !(4..=20).contains(&trial.len())
                || !trial.bytes().all(|b| b.is_ascii_lowercase())
                || !dictionary.exact(&romanize(&trial)).is_empty()
            {
                continue;
            }
            total += 1;
            for ch in trial.chars() {
                session.handle(Key::Char(ch));
            }
            let output = session.handle(Key::Space);
            if let Some(rank) = output.candidates.iter().position(|word| word == expected) {
                panel += 1;
                top8 += usize::from(rank < 8);
                first += usize::from(rank == 0);
                top16 += usize::from(rank < 16);
                let reverse = output.candidates.len() - rank;
                near += usize::from(rank.min(reverse) <= 3);
                let (key, count) = if reverse < rank {
                    (Key::Up, reverse)
                } else {
                    (Key::Down, rank)
                };
                for _ in 0..count {
                    session.handle(key);
                }
                assert_eq!(session.handle(Key::Enter).commit, expected, "{trial}");
            }
            session.flush();
        }
    }
    println!("trials={total} first={first} top8={top8} top16={top16} within_three_arrows={near} panel={panel}");
}
