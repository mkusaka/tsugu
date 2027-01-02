//! Replay synthetic daemon lists through the real standard Space/Enter path.
//! Never read a profile or emit input strings. Only aggregate counts leave.
use std::io::{self, BufRead};
use tsugu_input::{Dictionary, Engine, Key, Session};

fn main() {
    let dict = Dictionary::default();
    let (mut n, mut exact, mut available, mut changed) = (0, 0, 0, 0);
    for line in io::stdin().lock().lines() {
        let (reading, expected, preferred): (String, String, Vec<String>) =
            serde_json::from_str(&line.unwrap()).unwrap();
        let mut session = Session::new(Engine::Standard, dict.clone());
        for c in reading.chars() {
            assert!(session.handle(Key::Char(c)).commit.is_empty());
        }
        let before = session.handle(Key::Space);
        assert!(session.reading() == reading && !before.candidates.is_empty());
        let after = session
            .reorder_candidates(&preferred)
            .expect("fresh conversion");
        let commit = session.handle(Key::Enter).commit;
        assert!(after.candidates.first() == Some(&commit));
        assert!(before.candidates.contains(&commit));
        n += 1;
        exact += usize::from(commit == expected);
        available += usize::from(before.candidates.contains(&expected));
        changed += usize::from(before.candidates.first() != Some(&commit));
    }
    println!(
        "{}",
        serde_json::to_string(&(n, exact, available, changed)).unwrap()
    );
}
