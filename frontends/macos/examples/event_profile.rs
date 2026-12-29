//! Portable latency replay. Does not model AppKit IPC, real input or window rendering.
use std::{hint::black_box, time::Instant};
use tsugu_ime::{translate, Context, Worker};
use tsugu_input::{Dictionary, Engine, Session};

fn measure<T>(label: &str, mut op: impl FnMut(usize) -> T) {
    for i in 0..1000 {
        black_box(op(i));
    }
    let mut times = Vec::with_capacity(20_000);
    for i in 1000..21_000 {
        let start = Instant::now();
        black_box(op(i));
        times.push(start.elapsed().as_nanos());
    }
    times.sort_unstable();
    println!(
        "{label} p50={} p95={} p99={} ns",
        times[9999], times[18999], times[19799]
    );
}
fn main() {
    let mut dictionary = Dictionary::default();
    dictionary.compact();
    for (label, engine, keys) in [
        ("standard", Engine::Standard, "nihongo "),
        ("skk", Engine::Skk, "KaKu "),
        ("mixed", Engine::Standard, "rustでにほんご😀 "),
    ] {
        let mut events = keys
            .chars()
            .map(|c| {
                if c == ' ' {
                    (49, String::new())
                } else {
                    (0, c.to_string())
                }
            })
            .collect::<Vec<_>>();
        events.push((36, String::new()));
        let mut session = Session::new(engine, dictionary.clone());
        measure(label, |i| {
            let (code, text) = &events[i % events.len()];
            session.handle(translate(*code, 0, text).unwrap())
        });
    }
    let (signal, wait) = std::sync::mpsc::channel::<()>();
    let (entered, started) = std::sync::mpsc::channel();
    let worker = Worker::new(move |_| {
        let _ = entered.send(());
        let _ = wait.recv();
        String::new()
    });
    let context = Context {
        scope: "org.tsugu.test".into(),
        suffix: String::new(),
        caret: 4,
        prefix: "test".into(),
    };
    let _busy = worker.submit(context.clone()).unwrap();
    started.recv().unwrap();
    let _queued = worker.submit(context.clone()).unwrap();
    measure("queue-full", |_| {
        assert!(worker.submit(context.clone()).is_none())
    });
    drop(signal);
}
