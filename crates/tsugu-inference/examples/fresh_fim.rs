//! First-token latency with a resident model, no KV reuse and no prefetch.
use std::time::Instant;
use tsugu_inference::Model;

fn main() -> Result<(), String> {
    let count = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "20".into())
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or("expected 1 to 1000 trials")?;
    let start = Instant::now();
    let model = Model::load(std::env::var_os("TSUGU_MODEL").ok_or("missing Qwen fixture")?)?;
    println!(
        "prepared={} bytes load={} ms",
        model.prepared_bytes(),
        start.elapsed().as_millis()
    );
    let mut samples = Vec::with_capacity(count);
    for trial in 0..=count {
        let start = Instant::now();
        let token = model.complete("fn add(a: i32, b: i32) -> i32 {\n    ", "\n}\n", 1, &|| {
            false
        })?;
        let us = start.elapsed().as_micros();
        if token != "a" {
            return Err("unexpected FIM first token".into());
        }
        if trial == 0 {
            println!("first={us} us");
        } else {
            samples.push(us);
        }
    }
    samples.sort_unstable();
    println!(
        "fresh FIM n={count} p50={} p95={} us",
        samples[(count - 1) / 2],
        samples[(count * 95).div_ceil(100) - 1]
    );
    Ok(())
}
