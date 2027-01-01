use std::{hint::black_box, time::Instant};
use tsugu_input::{romanize, Dictionary, Engine, Key, Session};
fn measure<T>(label: &str, mut op: impl FnMut(usize) -> T) {
    for i in 0..1000 {
        black_box(op(i));
    }
    let mut samples = Vec::with_capacity(10000);
    for i in 0..10000 {
        let t = Instant::now();
        black_box(op(i));
        samples.push(t.elapsed().as_nanos());
    }
    samples.sort_unstable();
    println!(
        "{label} p50={} p95={} p99={} ns",
        samples[4999], samples[9499], samples[9899]
    );
}
fn main() {
    let mut d = Dictionary::default();
    let t = Instant::now();
    let keys: Vec<_> = (0..200000).map(|i| format!("よみ{i:06}")).collect();
    for (i, key) in keys.iter().enumerate() {
        d.insert(key, &format!("語{i}"), 100)
    }
    println!("Built 200k synthetic readings in {:?}", t.elapsed());
    for backend in ["tree", "compact"] {
        if backend == "compact" {
            let t = Instant::now();
            d.compact();
            println!("Compaction: {:?}", t.elapsed());
        }
        println!("Backend: {backend}");
        measure("exact", |i| d.exact(&keys[i * 7919 % keys.len()]));
        measure("predict", |i| {
            d.predict(&keys[i * 7919 % keys.len()][..8], 10)
        });
        measure("convert", |_| d.convert("にほんごにゅうりょくのてすと", 16));
        let mut session = d.clone();
        let t = Instant::now();
        session.insert("よみ000000", "user", 0);
        println!("First registration in clone: {:?}", t.elapsed());
    }
    let phrase = "nihongonyuuryokunotesuto";
    let long = phrase.repeat(8);
    measure("romaji", |_| romanize(phrase));
    measure("romaji_long", |_| romanize(&long));
    measure("romaji_mixed", |_| {
        romanize("RustのnihongonyuuryokuとGitHub.comでのhenkan")
    });
    for (engine, label) in [(Engine::Standard, "compose_24"), (Engine::Skk, "stream_24")] {
        let mut input = Session::new(engine, d.clone());
        measure(label, |_| {
            for c in phrase.chars() {
                black_box(input.handle(Key::Char(c)));
            }
            input.flush()
        });
    }
    let mut typo = tsugu_input::Composer::default();
    typo.replace("nihogno");
    measure("single_edit", |_| typo.corrections(&d));
    let mut s = Session::new(Default::default(), d);
    for c in "前👩🏽‍💻後".chars() {
        s.handle(Key::Char(c));
    }
    s.handle(Key::Left);
    measure("grapheme_replace_5_keys", |_| {
        black_box(s.handle(Key::Backspace));
        for c in "👩🏽‍💻".chars() {
            black_box(s.handle(Key::Char(c)));
        }
    });
    assert_eq!(s.flush(), "前👩🏽‍💻後");

    let cycle: Vec<_> = "nihongo"
        .chars()
        .map(Key::Char)
        .chain([Key::Space, Key::Enter, Key::Engine(Engine::Skk)])
        .chain("KaKu".chars().map(Key::Char))
        .chain([Key::Space, Key::Enter, Key::Engine(Engine::Standard)])
        .collect();
    let commits: String = cycle.iter().map(|&key| s.handle(key).commit).collect();
    assert_eq!(commits, "日本語描く");
    measure("ime_skk_cycle_17_keys", |_| {
        for &key in &cycle {
            black_box(s.handle(key));
        }
    });
    assert!(s.flush().is_empty());

    let keys: Vec<_> = "nihongonyuuryokunotesuto"
        .chars()
        .map(Key::Char)
        .chain([Key::Space, Key::Enter])
        .collect();
    // Continue the same trace when the sample counter resets after warm-up.
    let mut trace = keys.into_iter().cycle();
    measure("handle", |_| s.handle(trace.next().unwrap()));
}
