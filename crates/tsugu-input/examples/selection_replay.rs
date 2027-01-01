//! Check selection and partial commits on a stream of already composed readings.
//! Emit only counts and failing line numbers, never the source text.
use std::io::{self, BufRead};
use tsugu_input::{utf16_to_byte, Dictionary, Engine, Key, Session};

#[derive(Default, Debug, PartialEq)]
struct Totals {
    rows: usize,
    alternatives: usize,
    long: usize,
    partial: usize,
}

fn replay(dictionary: Dictionary, input: impl BufRead) -> io::Result<Totals> {
    let mut session = Session::new(Engine::Standard, dictionary);
    let mut totals = Totals::default();
    for (i, line) in input.lines().enumerate() {
        let reading = line?;
        // Skip comments, blanks and ASCII input that the composer might
        // treat as keystrokes. Other characters are already composed.
        if reading.is_empty() || reading.bytes().any(|b| b.is_ascii()) {
            continue;
        }
        let failure = |stage: &str| io::Error::other(format!("line {}: {stage}", i + 1));
        totals.rows += 1;
        totals.long += usize::from(reading.len() > 512);
        for c in reading.chars() {
            let out = session.handle(Key::Char(c));
            if !out.handled || !out.commit.is_empty() {
                return Err(failure("premature commit or unhandled input"));
            }
        }
        let panel = session.handle(Key::Space);
        if panel.candidates.is_empty() || session.reading() != reading {
            return Err(failure("initial conversion"));
        }
        let rank = totals.rows % panel.candidates.len().min(8);
        totals.alternatives += usize::from(rank > 0);
        let selected = &panel.candidates[rank];
        for _ in 0..rank {
            session.handle(Key::Space);
        }
        // Focus through the first segment that reaches the midpoint.
        let mut consumed = 0;
        let caret = loop {
            let focus = session.handle(Key::Right);
            let part = session.reading();
            if focus.preedit != *selected
                || part.is_empty()
                || !reading[consumed..].starts_with(&part)
            {
                return Err(failure(
                    "focus changed the selection or skipped reading text",
                ));
            }
            consumed += part.len();
            if consumed >= reading.len() / 2 {
                break utf16_to_byte(selected, focus.cursor_utf16)
                    .ok_or_else(|| failure("invalid UTF-16 cursor"))?;
            }
        };
        let partial = session.handle(Key::CommitSegment);
        let tail = &reading[consumed..];
        if partial.commit != selected[..caret] || partial.preedit != tail {
            return Err(failure("partial commit"));
        }
        totals.partial += usize::from(!tail.is_empty());
        if session.handle(Key::Enter).commit != tail || !session.reading().is_empty() {
            return Err(failure("remaining input"));
        }
    }
    if totals.rows == 0 {
        return Err(io::Error::other("no non-ASCII readings"));
    }
    Ok(totals)
}

fn main() -> io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .expect("compiled dictionary required");
    let totals = replay(Dictionary::open(path)?, io::stdin().lock())?;
    println!(
        "rows={} alternatives={} over_512_bytes={} partial={}",
        totals.rows, totals.alternatives, totals.long, totals.partial
    );
    Ok(())
}

#[test]
fn cycle_and_commit_an_alternate_before_an_emoji() {
    let mut d = Dictionary::empty();
    d.insert("きょう", "今日", 1);
    d.insert("きょう", "京", 2);
    let data = "# header\n\nASCII\nきょう😀\n";
    assert_eq!(
        replay(d, data.as_bytes()).unwrap(),
        Totals {
            rows: 1,
            alternatives: 1,
            long: 0,
            partial: 1
        }
    );
    assert!(replay(Dictionary::empty(), "# header\n".as_bytes()).is_err());
}
