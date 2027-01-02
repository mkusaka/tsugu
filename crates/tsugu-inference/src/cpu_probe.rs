//! Set TSUGU_CPU_PROBE for the manual CPU probes. The Apple ranking
//! profile also uses the shared first-token comparison on Accelerate.
use super::*;
use std::time::Instant;

#[test]
#[ignore = "manual CPU thread and prompt tile sweep"]
fn cpu_worker_tiles() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        eprintln!("CPU sweep skipped. Set TSUGU_CPU_PROBE and TSUGU_ZENZ_V2 to run it.");
        return;
    }
    let model = Model::load(std::env::var_os("TSUGU_ZENZ_V2").expect("missing v2")).unwrap();
    let pools = [1, 2, 4, 8].map(|threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
    });
    let text = model
        .kana_prompt
        .build("", "きょうはいいてんきです")
        .unwrap();
    let ids = model.tokenizer.encode(&text);
    let mut samples = vec![[Vec::new(), Vec::new()]; pools.len() * 3];
    let mut reference = None;
    for trial in 0..=5 {
        for index in 0..samples.len() {
            let arm = (index * 5 + trial * 7) % samples.len();
            let pool = &pools[arm / 3];
            let tile = [4, 8, 32][arm % 3];
            let (tokens, prefill, decode) = pool.install(|| {
                let scope = model.scoped("", "");
                let mut cache = Cache::default();
                let top = |v: &[f32]| {
                    v.iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                        .unwrap()
                        .0
                };
                let start = Instant::now();
                let row = scope
                    .prefill_tiled(&ids, &mut cache, tile, &|| false)
                    .unwrap();
                let first = top(&row);
                let prefill = start.elapsed().as_micros();
                let start = Instant::now();
                let second = top(&model
                    .decoder
                    .step(first, &mut cache, true, &|| false)
                    .unwrap());
                ((first, second), prefill, start.elapsed().as_micros())
            });
            assert_eq!(*reference.get_or_insert(tokens), tokens);
            assert_eq!(model.tokenizer.pieces[tokens.0], "今".as_bytes());
            if trial > 0 {
                samples[arm][0].push(prefill);
                samples[arm][1].push(decode);
            }
        }
    }
    for (arm, pair) in samples.into_iter().enumerate() {
        let [prefill, decode] = pair.map(|mut times| {
            times.sort_unstable();
            times[2]
        });
        println!(
            "workers={} tile={} tokens={} median_us prefill={prefill} decode={decode}",
            pools[arm / 3].current_num_threads(),
            [4, 8, 32][arm % 3],
            ids.len()
        );
    }
}

#[test]
#[ignore = "requires both zenz fixtures, run serially"]
fn interrupted_prompt_layers_match_uninterrupted_logits() {
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        let scope = model.scoped("interrupted", "kana");
        let prompt = model.kana_prompt.build("", "にほんご").unwrap();
        let ids = model.tokenizer.encode(&prompt);
        let expected = scope
            .prefill(&ids, &mut Cache::default(), &|| false)
            .unwrap();
        let mut done = false;
        for attempt in 1..=10 {
            let calls = std::cell::Cell::new(0);
            let result = scope.acquire(ids.clone(), &|| {
                calls.set(calls.get() + 1);
                calls.get() > 11
            });
            match result {
                Err(error) => assert_eq!(error, "cancelled"),
                Ok(lease) => {
                    let scores = &lease.entry.as_ref().unwrap().logits;
                    assert_eq!(scores, &expected);
                    assert!(attempt > 1);
                    println!("{key} attempts={attempt} logits={}", scores.len());
                    done = true;
                    break;
                }
            }
        }
        assert!(done);
    }
}

#[test]
#[ignore = "manual short-budget conversion and confidence checks"]
fn interrupted_kana_decode() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        let scope = model.scoped("interrupted-decode", "kana");
        for offer in [true, false] {
            let run = |cancel: &dyn Fn() -> bool| {
                if offer {
                    scope.offer("", "にほんご", cancel)
                } else {
                    scope.convert("", "にほんご", 24, cancel).ok()
                }
            };
            scope.clear();
            let reference = run(&|| false);
            assert_eq!(
                reference.as_deref(),
                (!offer || key == "TSUGU_ZENZ_V1").then_some("日本語")
            );
            for timed in [false, true] {
                scope.clear();
                let mut longest = 0;
                let mut total = 0;
                for attempt in 1..=64 {
                    let start = Instant::now();
                    let polls = std::cell::Cell::new(0);
                    let cancelled = std::cell::Cell::new(false);
                    let result = run(&|| {
                        polls.set(polls.get() + 1);
                        cancelled.set(if timed {
                            start.elapsed().as_millis() >= 40
                        } else {
                            polls.get() > 15
                        });
                        cancelled.get()
                    });
                    let elapsed = start.elapsed().as_micros();
                    longest = longest.max(elapsed);
                    total += elapsed;
                    if !cancelled.get() {
                        assert_eq!(result, reference);
                        println!("{key} offer={offer} timed={timed} attempts={attempt} total_us={total} longest_us={longest} final_us={elapsed}");
                        break;
                    }
                    assert!(result.is_none());
                    if attempt == 64 {
                        assert!(timed, "failed to resume under a fixed polling budget");
                        println!("{key} offer={offer} timed=true incomplete after {attempt} calls");
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "manual first and repeated Qwen FIM budgets"]
fn interrupted_qwen_completion() {
    use std::cell::Cell;
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    let model = Model::load(std::env::var_os("TSUGU_MODEL").expect("missing Qwen")).unwrap();
    let scope = model.scoped("interrupted", "rust");
    let prefix = "fn add(a: i32, b: i32) -> i32 {\n    ";
    let suffix = "\n}\n";
    let reference = scope.complete(prefix, suffix, 4, &|| false).unwrap();
    assert_eq!(reference, "a + b");
    for timed in [false, true] {
        scope.clear();
        let mut total = 0;
        let mut longest = 0;
        let mut progress = Vec::new();
        for attempt in 1..=48 {
            let mut seen = String::new();
            let checks = Cell::new(0);
            let start = Instant::now();
            let result = scope.stream(
                prefix,
                suffix,
                4,
                &|| {
                    checks.set(checks.get() + 1);
                    if timed {
                        start.elapsed().as_millis() >= 100
                    } else {
                        checks.get() > 32
                    }
                },
                |chunk| seen.push_str(chunk),
            );
            let elapsed = start.elapsed().as_micros();
            longest = longest.max(elapsed);
            total += elapsed;
            assert!(reference.starts_with(&seen));
            if !seen.is_empty() && progress.last().is_none_or(|&(_, n)| n < seen.len()) {
                progress.push((attempt, seen.len()));
            }
            match result {
                Ok(()) => {
                    assert_eq!(seen, reference);
                    println!("Qwen timed={timed} attempts={attempt} total_us={total} longest_us={longest} progress={progress:?}");
                    break;
                }
                Err(error) => assert_eq!(error, "cancelled"),
            }
            if attempt == 48 {
                println!("Qwen timed={timed} incomplete after {attempt} attempts total_us={total} longest_us={longest} progress={progress:?}");
                assert!(timed, "fixed-budget FIM made no progress");
            }
        }
    }
}

#[test]
#[ignore = "manual zenz first prompt CPU comparison"]
fn zenz_marker_probe() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let mut model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        if key == "TSUGU_ZENZ_V1" {
            // V1 is an experimental arm only. Its packed p95 regressed.
            assert!(model.marker.is_none());
            model.marker = model
                .decoder
                .kana_marker(model.tokenizer.encode(KANA_START));
        }
        assert!(model.marker.is_some(), "requires resident CPU zenz");
        compare_marker(key, model, true);
    }
}

pub(super) fn compare_marker(key: &str, mut model: Model, exact: bool) {
    let mut saved = None;
    for reading in ["にほんご", "きょうはいいてんきです"] {
        let ids = model
            .tokenizer
            .encode(&model.kana_prompt.build("", reading).unwrap());
        let mut samples = [Vec::new(), Vec::new()];
        let mut expected = None;
        let mut rows = [Vec::new(), Vec::new()];
        for trial in 0..=20 {
            for arm in [trial % 2, 1 - trial % 2] {
                if model.marker.is_some() != (arm == 1) {
                    std::mem::swap(&mut model.marker, &mut saved);
                }
                let scope = model.scoped("first", "kana");
                scope.clear();
                if trial == 0 {
                    // Stop before the first projection. A seeded run must
                    // already have exactly the three fixed marker tokens.
                    let error = scope.acquire(ids.clone(), &|| true).err().unwrap();
                    assert_eq!(error, "cancelled");
                    let slot = model.slot.lock().unwrap();
                    assert_eq!(slot.entry.as_ref().unwrap().ids, ids[..3 * arm]);
                    drop(slot);
                    scope.clear();
                }
                let start = Instant::now();
                let result = scope.convert("", reading, 1, &|| false).unwrap();
                let elapsed = start.elapsed().as_micros();
                let slot = model.slot.lock().unwrap();
                let entry = slot.entry.as_ref().unwrap();
                assert_eq!(entry.ids, ids);
                assert_eq!(entry.logits.len(), 6000);
                assert_eq!(*expected.get_or_insert_with(|| result.clone()), result);
                rows[arm].push(entry.logits.clone());
                if trial > 0 {
                    samples[arm].push(elapsed);
                }
            }
        }
        if exact {
            let mut distributions = rows.iter().flatten();
            let first = distributions.next().unwrap();
            for row in distributions {
                assert!(first
                    .iter()
                    .zip(row)
                    .all(|(a, b)| a.to_bits() == b.to_bits()));
            }
        } else {
            crate::backend_parity::compare(key, "Accelerate marker", &rows[0], &rows[1]);
        }
        let wins = samples[0]
            .iter()
            .zip(&samples[1])
            .filter(|(a, b)| b < a)
            .count();
        let times = samples.map(|mut x| {
            x.sort_unstable();
            (
                x[9],
                x[18],
                x.iter().filter(|&&t| t < 40_000).count(),
                x.iter().filter(|&&t| t <= 50_000).count(),
            )
        });
        println!("{key} tokens={} wins={wins}/20 (median_us, p95_us, under_40ms, within_50ms) baseline={:?} marker={:?}", ids.len(), times[0], times[1]);
    }
}
