//! Synthetic mixed input through the same Session API as the native front end.
//! Pass one compiled dictionary. Only aggregate timings are printed.
#![forbid(unsafe_code)]
use std::{collections::BTreeMap, hint::black_box, time::Instant};
use tsugu_input::{Dictionary, Engine, Key, Session};

const MIXED: &str = concat!(
    "RustのAPIをこうかいするまえにCargo.tomlの",
    "せっていをほぞんしてけんさくけっかをひょうじする",
);

fn main() {
    let d = Dictionary::open(
        std::env::args_os()
            .nth(1)
            .expect("expected a compiled dictionary"),
    )
    .expect("dictionary unavailable");
    let mut times: BTreeMap<&str, Vec<u128>> = BTreeMap::new();
    for rep in 0..108 {
        let mut s = Session::new(Engine::Standard, d.clone());
        let mut step = |label, key| {
            let t = Instant::now();
            let o = black_box(s.handle(key));
            let elapsed = t.elapsed().as_nanos();
            if rep >= 8 {
                times.entry(label).or_default().push(elapsed);
            }
            o
        };
        for c in MIXED.chars() {
            step("append", Key::Char(c));
        }
        let first = step("space", Key::Space);
        step("focus_right", Key::Right);
        step("focus_left", Key::Left);
        step("escape", Key::Escape);
        for _ in 0..12 {
            step("left", Key::Left);
        }
        for c in ['あ', 'い', 'う'] {
            step("insert", Key::Char(c));
            step("respace", Key::Space);
            step("cancel", Key::Escape);
            step("backspace", Key::Backspace);
        }
        let restored = step("restore", Key::Space);
        assert!(first == restored);
        assert!(step("commit", Key::Enter).commit == first.preedit);
    }
    for (k, mut v) in times {
        v.sort_unstable();
        println!(
            "{k} n={} p95_ns={} p99_ns={}",
            v.len(),
            v[v.len() * 95 / 100 - 1],
            v[v.len() * 99 / 100 - 1]
        );
    }
}
