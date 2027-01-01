//! Measure explicit reconversion with a local compiled dictionary.
//! Only fixed public inputs and timings are printed.
use std::time::Instant;
use tsugu_input::{Dictionary, Engine, Session};

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .expect("compiled dictionary required");
    let start = Instant::now();
    let mut session = Session::new(Engine::Standard, Dictionary::open(path)?);
    println!("open {} us", start.elapsed().as_micros());
    for selection in [
        "APIの変更",
        "この問題を確認します",
        "cargoで日本語を入力",
        "今日",
        "今日は日本語です",
        "東京大学のcargo🦀謎",
        "本日の打ち合わせは午後です",
    ] {
        session.reconvert(selection);
        session.flush();
        let mut samples = [0; 31];
        for sample in &mut samples {
            let t = Instant::now();
            let out = session.reconvert(selection);
            *sample = t.elapsed().as_micros();
            assert!(out.handled);
            session.flush();
        }
        samples.sort_unstable();
        println!("{selection} p50={} us p95={} us", samples[15], samples[29]);
    }
    Ok(())
}
