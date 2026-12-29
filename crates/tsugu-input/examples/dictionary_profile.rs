//! Driven by tests/real_dictionary.py. Pause at each RSS checkpoint so
//! the parent can sample this process without platform-specific Rust FFI.
#![forbid(unsafe_code)]
use std::{
    hint::black_box,
    io::{self, Write},
    path::Path,
    time::Instant,
};
use tsugu_input::{Dictionary, Engine, Key, Session};

fn checkpoint(stage: &str) -> io::Result<()> {
    println!("{stage}");
    io::stdout().flush()?;
    let mut ack = String::new();
    io::stdin().read_line(&mut ack)?;
    if ack != "\n" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn measure(dict: &Dictionary, session: &mut Session, reading: &str) -> [u128; 3] {
    let start = Instant::now();
    black_box(dict.prefixes(reading).count());
    let lookup = start.elapsed().as_nanos();

    let start = Instant::now();
    let candidates = dict.convert(reading, 8);
    let convert = start.elapsed().as_nanos();
    assert!(!black_box(&candidates).is_empty());

    let start = Instant::now();
    for c in reading.chars() {
        black_box(session.handle(Key::Char(c)));
    }
    let selected = session.handle(Key::Space);
    let result = session.handle(Key::Enter);
    let commit = start.elapsed().as_nanos();
    assert!(!result.commit.is_empty() && result.commit == selected.preedit);
    assert!(result.preedit.is_empty());
    [lookup, convert, commit]
}

fn main() -> io::Result<()> {
    let mut rows = Vec::new();
    for line in io::stdin().lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        rows.push(line);
    }
    let first = rows.first().ok_or(io::ErrorKind::InvalidInput)?;
    checkpoint("before")?;
    let start = Instant::now();
    let dict = Dictionary::from_profile(Path::new("."))?;
    let open = start.elapsed().as_nanos();
    checkpoint("open")?;
    let mut session = Session::new(Engine::Standard, dict.clone());
    let cold = measure(&dict, &mut session, first);
    for row in rows.iter().skip(1) {
        measure(&dict, &mut session, row);
    }
    let mut samples = Vec::with_capacity(rows.len() * 5);
    for _ in 0..5 {
        for row in &rows {
            samples.push(measure(&dict, &mut session, row));
        }
    }
    checkpoint("warm")?;
    black_box((&dict, &session));
    println!("{open}");
    for [lookup, convert, commit] in [cold].into_iter().chain(samples) {
        println!("{lookup} {convert} {commit}");
    }
    Ok(())
}
