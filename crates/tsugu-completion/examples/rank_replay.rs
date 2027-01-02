//! Replay synthetic daemon lists through the real standard Space/Enter path.
//! Never read a profile or emit input strings. Only aggregate counts leave.
use std::io::{self, BufRead};
use tsugu_input::{Dictionary, Engine, Key, Session};

fn start(dict: &Dictionary, reading: &str) -> Session {
    let mut session = Session::new(Engine::Standard, dict.clone());
    for c in reading.chars() {
        assert!(session.handle(Key::Char(c)).commit.is_empty());
    }
    session
}

fn main() {
    let dict = Dictionary::default();
    let (mut n, mut exact, mut available, mut changed) = (0, 0, 0, 0);
    for line in io::stdin().lock().lines() {
        let (reading, expected, preferred, extra): (
            String,
            String,
            Option<Vec<String>>,
            Option<String>,
        ) = serde_json::from_str(&line.unwrap()).unwrap();
        let mut session = start(&dict, &reading);
        let before = session.handle(Key::Space);
        assert!(session.reading() == reading && !before.candidates.is_empty());
        let mut candidates = before.candidates.clone();
        if let Some(order) = preferred {
            assert!(extra.is_none());
            candidates = session
                .reorder_candidates(&order)
                .expect("fresh conversion")
                .candidates;
        } else if let Some(extra) = extra {
            if let Some(after) = session.offer_candidate(&reading, &extra) {
                candidates.push(extra.clone());
                assert!(after.candidates == candidates && after.selected == before.selected);
                // Selecting the extra and accepting the default are independent actions.
                let mut select = start(&dict, &reading);
                select.handle(Key::Space);
                select.offer_candidate(&reading, &extra).unwrap();
                assert!(select.handle(Key::Select(candidates.len() - 1)).commit == extra);
            }
        }
        let commit = session.handle(Key::Enter).commit;
        assert!(candidates.first() == Some(&commit));
        assert!(before.candidates.contains(&commit));
        n += 1;
        exact += usize::from(commit == expected);
        available += usize::from(candidates.contains(&expected));
        changed += usize::from(before.candidates.first() != Some(&commit));
    }
    println!(
        "{}",
        serde_json::to_string(&(n, exact, available, changed)).unwrap()
    );
}
