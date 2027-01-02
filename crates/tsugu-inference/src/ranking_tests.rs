//! Compare shared candidate prefixes against independent teacher forcing.
//! Run serially with the two public zenz fixtures. Never print model paths.
use super::*;
use std::time::Instant;

fn independent(scope: &Scoped<'_>, reading: &str, candidates: &[String]) -> Vec<String> {
    let prompt = scope.kana_prompt.build("", reading).unwrap();
    let mut lease = scope
        .acquire(scope.tokenizer.encode(&prompt), &|| false)
        .unwrap();
    let entry = lease.entry.as_mut().unwrap();
    let partition = logsumexp(&entry.logits);
    let mut ranked = Vec::new();
    for item in candidates {
        let ids = scope.tokenizer.encode(item);
        entry.cache.rewind(entry.ids.len());
        let mut score = entry.logits[ids[0]] - partition;
        for (i, &id) in ids.iter().enumerate() {
            let scores = scope
                .decoder
                .step(id, &mut entry.cache, true, &|| false)
                .unwrap();
            let next = ids.get(i + 1).copied().unwrap_or(scope.tokenizer.eos);
            score += scores[next] - logsumexp(&scores);
        }
        ranked.push((score, item.clone()));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked.into_iter().map(|(_, item)| item).collect()
}

#[test]
#[ignore = "requires TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2, run optimized"]
fn compare_zenz_ranking() {
    for name in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(name).expect("missing fixture")).unwrap();
        let scope = model.scoped("ranking-fixture", "kana");
        for (reading, options) in [
            (
                "にほんごにゅうりょく",
                ["日本語入力", "日本語にゅうりょく", "日本語入浴"],
            ),
            ("へんかん", ["変換", "返還", "へんかん"]),
        ] {
            let candidates = options.map(str::to_owned);
            let prompt = model.kana_prompt.build("", reading).unwrap();
            drop(
                scope
                    .acquire(model.tokenizer.encode(&prompt), &|| false)
                    .unwrap(),
            );
            let mut times = [Vec::new(), Vec::new(), Vec::new()];
            for round in 0..3 {
                // Preserve the prompt while resetting candidate scores.
                scope
                    .acquire(model.tokenizer.encode(&prompt), &|| false)
                    .unwrap()
                    .entry
                    .as_mut()
                    .unwrap()
                    .likelihoods
                    .clear();
                let mut results = [Vec::new(), Vec::new()];
                for arm in [round % 2, 1 - round % 2] {
                    let start = Instant::now();
                    results[arm] = if arm == 0 {
                        independent(&scope, reading, &candidates)
                    } else {
                        scope.rerank("", reading, &candidates, &|| false).unwrap()
                    };
                    times[arm].push(start.elapsed().as_micros());
                }
                assert_eq!(results[0], results[1]);
                let start = Instant::now();
                let retry = scope.rerank("", reading, &candidates, &|| false).unwrap();
                times[2].push(start.elapsed().as_micros());
                assert_eq!(retry, results[0]);
            }
            let [baseline, shared, retry] = times.map(|mut t| {
                t.sort_unstable();
                t[1]
            });
            println!(
                "{name} {reading} median_us independent={baseline} shared={shared} retry={retry}"
            );
        }
    }
}

#[test]
#[ignore = "requires TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2, run optimized"]
fn zenz_conversion_rank_retry() {
    for name in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(name).expect("missing fixture")).unwrap();
        let scope = model.scoped("ranking-fixture", "kana");
        let items = ["二本語", "日本語"].map(str::to_owned);
        let run = |cancel: &dyn Fn() -> bool| {
            let text = scope.convert("", "にほんご", 24, cancel).unwrap();
            let ranked = scope.rerank("", "にほんご", &items, cancel).unwrap();
            (text, ranked)
        };
        let start = Instant::now();
        let expected = run(&|| false);
        let initial = start.elapsed().as_micros();
        assert_eq!(expected.0, "日本語");
        assert_eq!(expected.1[0], "日本語");
        let mut retries = [0; 21];
        for time in &mut retries {
            let now = Instant::now();
            let result = run(&|| false);
            *time = now.elapsed().as_micros();
            assert_eq!(result, expected);
        }
        retries.sort_unstable();
        println!(
            "{name} convert_rank_us fresh={initial} retry_p50={} retry_p95={}",
            retries[10], retries[19]
        );
        let offer = scope.offer("", "にほんご", &|| false);
        assert_eq!(offer.is_some(), name == "TSUGU_ZENZ_V1");
    }
}

#[test]
#[ignore = "requires TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2, run optimized"]
fn compare_generated_score_reuse() {
    for name in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(name).expect("missing fixture")).unwrap();
        let scope = model.scoped("ranking-fixture", "kana");
        let items = ["二本語", "日本語"].map(str::to_owned);
        let mut times = [Vec::new(), Vec::new()];
        let mut checks = [0, 0];
        for trial in 0..5 {
            for arm in [trial % 2, 1 - trial % 2] {
                scope.clear();
                let polls = std::cell::Cell::new(0);
                let cancel = || {
                    polls.set(polls.get() + 1);
                    false
                };
                let start = Instant::now();
                let text = if arm == 0 {
                    let prompt = model.kana_prompt.build("", "にほんご").unwrap();
                    scope.complete(&prompt, "", 24, &cancel).unwrap()
                } else {
                    scope.convert("", "にほんご", 24, &cancel).unwrap()
                };
                let ranked = scope.rerank("", "にほんご", &items, &cancel).unwrap();
                times[arm].push(start.elapsed().as_micros());
                checks[arm] = polls.get();
                assert_eq!(text, "日本語");
                assert_eq!(ranked, ["日本語", "二本語"]);
            }
            assert!(checks[1] < checks[0]);
        }
        let [baseline, reused] = times.map(|mut t| {
            t.sort_unstable();
            t[2]
        });
        println!("{name} convert_rank_us independent={baseline} reused={reused} checks={checks:?}");
    }
}

#[test]
#[ignore = "manual CPU interrupted ranking on zenz fixtures"]
fn interrupted_zenz_ranking() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        let scope = model.scoped("ranking-retry", "kana");
        let candidates = ["日本語", "日本", "日本語入力"].map(str::to_owned);
        let reading = "にほんご";
        let prompt = model
            .tokenizer
            .encode(&model.kana_prompt.build("", reading).unwrap());
        let warm = || {
            scope.clear();
            drop(scope.acquire(prompt.clone(), &|| false).unwrap());
        };
        warm();
        let start = Instant::now();
        let expected = scope.rerank("", reading, &candidates, &|| false).unwrap();
        let uninterrupted = start.elapsed().as_micros();
        let scores = || {
            model
                .slot
                .lock()
                .unwrap()
                .entry
                .as_ref()
                .unwrap()
                .likelihoods
                .clone()
        };
        let reference = scores();
        for timed in [false, true] {
            warm();
            let mut total = 0;
            let mut longest = 0;
            for attempt in 1..=64 {
                let polls = std::cell::Cell::new(0);
                let start = Instant::now();
                let result = scope.rerank("", reading, &candidates, &|| {
                    polls.set(polls.get() + 1);
                    if timed {
                        start.elapsed().as_millis() >= 40
                    } else {
                        polls.get() > 15
                    }
                });
                let elapsed = start.elapsed().as_micros();
                total += elapsed;
                longest = longest.max(elapsed);
                match result {
                    Ok(order) => {
                        assert_eq!(order, expected);
                        assert_eq!(scores(), reference);
                        println!("{key} timed={timed} attempts={attempt} uninterrupted_us={uninterrupted} total_us={total} longest_us={longest}");
                        break;
                    }
                    Err(error) => assert_eq!(error, "cancelled"),
                }
                if attempt == 64 {
                    assert!(timed, "failed to resume under a fixed polling budget");
                    println!("{key} timed=true incomplete after {attempt} calls");
                }
            }
        }
    }
}

#[test]
#[ignore = "manual CPU quick ranking after an interrupted kana edit"]
fn quick_rank_after_edit() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    use std::{cell::Cell, time::Duration};
    const LIMIT: Duration = Duration::from_millis(40);
    const TRIALS: usize = 12;
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        let scope = model.scoped("quick-edit", "kana");
        let old = model
            .tokenizer
            .encode(&model.kana_prompt.build("", "かなく").unwrap());
        let before = ["仮名く", "かなく"].map(str::to_owned);
        let choices = ["仮名", "かな"].map(str::to_owned);
        let query =
            |cancel: &dyn Fn() -> bool| scope.confident_candidate("", "かな", &choices, cancel);
        let logits = || {
            model
                .slot
                .lock()
                .unwrap()
                .entry
                .as_ref()
                .unwrap()
                .logits
                .clone()
        };
        assert_eq!(query(&|| false), Some(1));
        let expected = logits();
        // Interleave cold, fixed-work and interactive interruptions.
        let cases = [
            None,
            Some(4),
            Some(6),
            Some(8),
            Some(9),
            Some(10),
            Some(11),
            Some(0),
        ];
        let mut hits = [0; 8];
        for trial in 0..TRIALS {
            for i in 0..cases.len() {
                let arm = (trial + i) % cases.len();
                scope.clear();
                match cases[arm] {
                    None => {}
                    Some(0) => {
                        let start = Instant::now();
                        scope.confident_candidate("", "かなく", &before, &|| {
                            start.elapsed() >= LIMIT
                        });
                    }
                    Some(layers) => {
                        let polls = Cell::new(0);
                        let result = scope.acquire(old.clone(), &|| {
                            polls.set(polls.get() + 1);
                            polls.get() == 4 * layers + 1
                        });
                        assert!(matches!(result, Err(e) if e == "cancelled"));
                    }
                }
                let start = Instant::now();
                let result = query(&|| start.elapsed() >= LIMIT);
                if start.elapsed() < LIMIT && result == Some(1) {
                    hits[arm] += 1;
                }
                // A retry verifies correctness only. It never counts as timely.
                assert_eq!(result.or_else(|| query(&|| false)), Some(1));
                assert_eq!(logits(), expected);
            }
        }
        println!("{key} quick_rank_under_40ms trials_per_case={TRIALS} cold,L4,L6,L8,L9,L10,L11,timed={hits:?}");
    }
}

#[test]
#[ignore = "manual CPU teacher-forced path retry with prepared zenz fixtures"]
fn prepared_path_retry() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() || Model::prepare_budget() < 384 << 20 {
        return;
    }
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        assert!(model.decoder.prepared_ranking());
        let scope = model.scoped("path-retry", "kana");
        let reading = "しゅうせいのおねがい";
        let mut options =
            ["修正のお願い", "修正のおねがい", "しゅうせいのお願い"].map(str::to_owned);
        let scores = || {
            model
                .slot
                .lock()
                .unwrap()
                .entry
                .as_ref()
                .unwrap()
                .likelihoods
                .clone()
        };
        // With no conversion the ordinary serial path computes every score.
        let expected = scope.rerank("", reading, &options, &|| false).unwrap();
        let reference = scores();
        scope.clear();
        assert_eq!(
            scope.convert("", reading, 24, &|| false).unwrap(),
            options[0]
        );
        let polls = std::cell::Cell::new(0);
        let interrupted = scope.rerank("", reading, &options, &|| {
            polls.set(polls.get() + 1);
            polls.get() == 4 + 49
        });
        assert_eq!(interrupted.unwrap_err(), "cancelled");
        assert_eq!(scores().len(), 1);
        options.reverse();
        polls.set(0);
        let order = scope
            .rerank("", reading, &options, &|| {
                polls.set(polls.get() + 1);
                polls.get() > 6
            })
            .unwrap();
        assert_eq!(order, expected);
        let completed = scores();
        assert_eq!(completed.len(), 2);
        for (ids, score) in completed {
            assert_eq!(score.to_bits(), reference[&ids].to_bits());
        }
        println!("{key} prepared path resumed through EOS");
    }
}

#[test]
#[ignore = "manual CPU dictionary verification with prepared zenz fixtures"]
fn verify_conversion_candidates() {
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() || Model::prepare_budget() < 384 << 20 {
        return;
    }
    use std::cell::Cell;
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).expect("missing fixture")).unwrap();
        assert!(model.decoder.prepared_ranking());
        let scope = model.scoped("conversion", "kana");
        let reading = "にほんご";
        let prompt = model
            .tokenizer
            .encode(&model.kana_prompt.build("", reading).unwrap());
        let path = model.tokenizer.encode("日本語");
        let score = || {
            let slot = model.slot.lock().unwrap();
            slot.entry
                .as_ref()
                .unwrap()
                .likelihoods
                .get(&path)
                .map(|v| v.to_bits())
        };
        assert_eq!(scope.convert("", reading, 24, &|| false).unwrap(), "日本語");
        let expected = score().unwrap();
        let cases = ["日本語", "日本人", "日本語です", "日米", "二本語", "日本"];
        for candidate in cases {
            let options = [candidate.to_owned()];
            for limit in [2, 3, 4, 24] {
                scope.clear();
                let answer = scope
                    .convert_with_candidates("", reading, limit, &options, &|| false)
                    .unwrap();
                assert_eq!(answer, "日本語".chars().take(limit).collect::<String>());
                assert_eq!(score(), (limit >= 4).then_some(expected));
                assert_eq!(scope.convert("", reading, 24, &|| false).unwrap(), "日本語");
                assert_eq!(score(), Some(expected));
            }
        }
        for stop in [4, 13, 51, 52, 53, 54, 55, 56, 57] {
            scope.clear();
            drop(scope.acquire(prompt.clone(), &|| false).unwrap());
            let choices = ["二本語", "日本語です"].map(str::to_owned);
            let polls = Cell::new(0);
            let run = |maximum| {
                polls.set(0);
                scope.convert_with_candidates("", reading, 24, &choices, &|| {
                    polls.set(polls.get() + 1);
                    polls.get() >= maximum
                })
            };
            assert_eq!(run(stop).unwrap_err(), "cancelled");
            assert_eq!(score(), None);
            // Before projection the hidden rows suffice for retry. After
            // verification only UTF-8 replay and cancellation polls remain.
            let budget = if stop >= 53 {
                9
            } else if stop == 52 {
                10
            } else {
                58
            };
            assert_eq!(run(budget).unwrap(), "日本語");
            assert_eq!(score(), Some(expected));
        }
        println!("{key} candidate mismatches, EOS and checkpoints matched");
    }
}
