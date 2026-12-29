use std::{hint::black_box, time::Instant};
use tsugu_input::{romanize, Dictionary, Key, Session};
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
    measure("romaji", |_| romanize("nihongonyuuryokunotesuto"));
    let mut typo = tsugu_input::Composer::default();
    typo.replace("nihogno");
    measure("single_edit", |_| typo.corrections(&d));
    let mut s = Session::new(Default::default(), d);
    let keys: Vec<_> = "nihongonyuuryokunotesuto"
        .chars()
        .map(Key::Char)
        .chain([Key::Space, Key::Enter])
        .collect();
    measure("handle", |i| s.handle(keys[i % keys.len()]));
}
