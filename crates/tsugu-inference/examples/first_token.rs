//! Controlled first-token comparison on synthetic input. The prior edit is
//! timed separately: prefetch shifts work earlier and can increase total cost.
use std::time::{Duration, Instant};
use tsugu_inference::Model;

fn measure(
    model: &Model,
    label: &str,
    input: &str,
    expected: &str,
    code: bool,
    count: usize,
) -> Result<(), String> {
    let scope = model.scoped("first-token-probe", if code { "rust" } else { "kana" });
    let before = &input[..input.char_indices().next_back().unwrap().0];
    let run = |prefix: &str| {
        let start = Instant::now();
        let value = if code {
            scope.complete(prefix, "\n}\n", 1, &|| false)?
        } else {
            scope.convert("", prefix, 1, &|| false)?
        };
        let micros = start.elapsed().as_micros();
        if prefix == input && value != expected {
            return Err(format!("unexpected first token for {label}"));
        }
        Ok(micros)
    };

    // Alternate order, clear the KV lease between arms and exclude warmup.
    let mut samples = [vec![], vec![], vec![], vec![], vec![]];
    for trial in 0..=count {
        let mut elapsed = [0; 5];
        for arm in [trial % 2, 1 - trial % 2] {
            scope.clear();
            if arm == 0 {
                elapsed[0] = run(input)?;
            } else {
                elapsed[1] = run(before)?;
                elapsed[2] = run(input)?;
                elapsed[3] = elapsed[1] + elapsed[2];
                elapsed[4] = run(input)?;
            }
        }
        if trial > 0 {
            for (sample, us) in samples.iter_mut().zip(elapsed) {
                sample.push(us);
            }
        }
    }
    for (path, mut samples) in ["fresh", "prior", "append", "prior+append", "exact"]
        .into_iter()
        .zip(samples)
    {
        samples.sort_unstable();
        println!(
            "{label} {path} n={count} p50={} p95={} us",
            samples[(count - 1) / 2],
            samples[(count * 95).div_ceil(100) - 1]
        );
    }
    Ok(())
}

fn measure_deadline(model: &Model, count: usize) -> Result<(), String> {
    const BUDGET: Duration = Duration::from_millis(40);
    let scope = model.scoped("first-token-probe", "kana");
    if scope.convert("", "にほんご", 1, &|| false)? != "日" {
        return Err("unexpected warmup token".into());
    }
    let mut hits = [0usize; 12];
    for _ in 0..count {
        scope.clear();
        // Retain partial progress only within a trial. A projection can
        // overrun the last cancellation poll, so check delivery time too.
        for hit in &mut hits {
            let start = Instant::now();
            let result = scope.convert("", "にほんご", 1, &|| start.elapsed() >= BUDGET);
            let elapsed = start.elapsed();
            match result {
                Ok(text) if text != "日" => return Err("unexpected first token".into()),
                Ok(_) if elapsed < BUDGET => {
                    *hit += 1;
                    break;
                }
                Err(error) if error != "cancelled" => return Err(error),
                _ => {}
            }
        }
    }
    let missed = count - hits.iter().sum::<usize>();
    println!(
        "deadline_ms=40 trials={count} first={} immediate_retry={} missed={missed} hits_by_attempt={hits:?}",
        hits[0], hits[1]
    );
    Ok(())
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (key, deadline) = match args.next().as_deref() {
        Some("v1") => ("TSUGU_ZENZ_V1", false),
        Some("v2") => ("TSUGU_ZENZ_V2", false),
        Some("qwen") => ("TSUGU_MODEL", false),
        Some("v1-deadline") => ("TSUGU_ZENZ_V1", true),
        Some("v2-deadline") => ("TSUGU_ZENZ_V2", true),
        _ => return Err("expected v1, v2, qwen, v1-deadline or v2-deadline".into()),
    };
    let count = args
        .next()
        .unwrap_or_else(|| "20".into())
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or("expected 1 to 1000 trials")?;
    let model = Model::load(std::env::var_os(key).ok_or("missing fixture")?)?;
    println!("{key} prepared={} bytes", model.prepared_bytes());
    if deadline {
        return measure_deadline(&model, count);
    }
    if key == "TSUGU_MODEL" {
        measure(
            &model,
            "fim",
            "fn add(a: i32, b: i32) -> i32 {\n    ",
            "a",
            true,
            count,
        )
    } else {
        measure(&model, "short", "へんかん", "変", false, count)?;
        measure(&model, "long", "きょうはいいてんきです", "今", false, count)
    }
}
