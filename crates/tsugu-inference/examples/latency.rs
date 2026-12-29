//! Verify and time the public checkpoints on fixed synthetic inputs.
//! No user documents or paths appear in the report.
use std::time::Instant;
use tsugu_inference::Model;

fn sample(
    label: &str,
    count: usize,
    mut run: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let mut us = Vec::with_capacity(count);
    for _ in 0..count {
        let start = Instant::now();
        run()?;
        us.push(start.elapsed().as_micros());
    }
    us.sort_unstable();
    println!(
        "{label} n={count} p50={} p95={} us",
        us[(count - 1) / 2],
        us[(count * 95).div_ceil(100) - 1]
    );
    Ok(())
}

fn main() -> Result<(), String> {
    let count = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "20".into())
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or("expected 1 to 1000 trials")?;
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2", "TSUGU_MODEL"] {
        let start = Instant::now();
        let model = Model::load(std::env::var_os(key).ok_or("missing fixture")?)?;
        println!(
            "{key} load={} ms prepared={} bytes",
            start.elapsed().as_millis(),
            model.prepared_bytes()
        );
        if key == "TSUGU_MODEL" {
            let scope = model.scoped("benchmark", "rust");
            let prefix = "fn add(a: i32, b: i32) -> i32 {\n    ";
            let suffix = "\n}\n";
            sample("fresh FIM first token", count, || {
                scope.clear();
                let out = scope.complete(prefix, suffix, 1, &|| false)?;
                if out != "a" {
                    return Err("unexpected FIM token".into());
                }
                Ok(())
            })?;
            sample("repeated FIM first token", count, || {
                let out = scope.complete(prefix, suffix, 1, &|| false)?;
                if out != "a" {
                    return Err("unexpected cached token".into());
                }
                Ok(())
            })?;
        } else {
            let scope = model.scoped("benchmark", "kana");
            for (reading, expected) in [
                ("へんかん", "変換"),
                ("きょうはいいてんきです", "今日はいい天気です"),
            ] {
                sample(reading, count, || {
                    scope.clear();
                    if scope.convert("", reading, 24, &|| false)? != expected {
                        return Err("unexpected kana conversion".into());
                    }
                    Ok(())
                })?;
            }
        }
    }
    Ok(())
}
