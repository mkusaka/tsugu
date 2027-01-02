//! Time the real reranker through its existing cancellation polls. No
//! instrumentation is linked into the daemon, even with probes enabled.
use super::Model;
use std::cell::RefCell;
use std::time::Instant;

const PROJECTIONS: usize = 12 * 4;
const POLLS: usize = PROJECTIONS + 2;
const TRIALS: usize = 20;
const BUDGET_US: u128 = 40_000;

fn phases(polls: &[u128]) -> [u128; 5] {
    let mut result = [0; 5];
    let (slots, rest) = polls.as_chunks::<POLLS>();
    assert!(rest.is_empty());
    for tile in slots {
        // The four dense-layer polls precede QKV, attention output,
        // activation and down projection. The last two enclose the head.
        for (i, bounds) in tile.windows(2).enumerate() {
            let phase = if i == PROJECTIONS { 4 } else { i % 4 };
            result[phase] += bounds[1] - bounds[0];
        }
    }
    result
}

#[test]
fn phase_intervals_exclude_gaps_between_tiles() {
    let tile = |base| (0..POLLS as u128).map(move |i| base + i);
    let polls: Vec<_> = tile(0).chain(tile(1000)).collect();
    assert_eq!(phases(&polls), [24, 24, 24, 24, 2]);
}

fn measure(model: &Model, key: &str, reading: &str, choices: &[&str]) {
    let scoped = model.scoped("synthetic-profile", "kana");
    let candidates: Vec<_> = choices.iter().map(|s| s.to_string()).collect();
    let mut paths = std::collections::HashSet::new();
    for candidate in &candidates {
        let ids = model.tokenizer.encode(candidate);
        for n in 1..=ids.len() {
            paths.insert(ids[..n].to_vec());
        }
    }
    let steps = paths.len();
    let count = 1 + POLLS + candidates.len() + steps * POLLS + 1;
    let reference = scoped.rerank("", reading, &candidates, &|| false).unwrap();
    let mut samples = Vec::with_capacity(TRIALS);
    let mut hits = [0; 2];
    for _ in 0..TRIALS {
        scoped.clear();
        let times = RefCell::new(Vec::with_capacity(count));
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        let before = calls();
        let start = Instant::now();
        let ranked = scoped
            .rerank("", reading, &candidates, &|| {
                times.borrow_mut().push(start.elapsed().as_nanos());
                false
            })
            .unwrap();
        let total = start.elapsed().as_nanos();
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        {
            let after = calls();
            assert_eq!(
                [after[0] - before[0], after[1] - before[1]],
                [PROJECTIONS, 1 + steps * (PROJECTIONS + 1)],
                "unexpected Accelerate fallback"
            );
        }
        assert_eq!(ranked, reference);
        let times = times.into_inner();
        assert_eq!(times.len(), count, "reranker checkpoint layout changed");
        let prompt = times[POLLS + 1];
        hits[0] += usize::from(prompt < BUDGET_US * 1000);
        hits[1] += usize::from(total < BUDGET_US * 1000);
        let pre = phases(&times[1..=POLLS]);
        let score = phases(&times[1 + POLLS + choices.len()..count - 1]);
        let mut row = vec![prompt, total - prompt, total];
        row.extend(pre);
        row.extend(score);
        samples.push(row);
    }
    let labels = [
        "prefill",
        "scoring",
        "total",
        "pre_qkv_attn",
        "pre_out",
        "pre_up_act",
        "pre_down",
        "pre_head",
        "score_qkv_attn",
        "score_out",
        "score_up_act",
        "score_down",
        "score_head",
    ];
    println!("{key} chars={} candidates={} decode_steps={steps} trials={TRIALS} prefill_under_40ms={} full_under_40ms={}",reading.chars().count(),choices.len(),hits[0], hits[1]);
    for (index, name) in labels.iter().enumerate() {
        samples.sort_unstable_by_key(|s| s[index]);
        println!(
            "  {name} p50_us={} p95_us={}",
            samples[TRIALS / 2 - 1][index] / 1000,
            samples[(TRIALS * 95).div_ceil(100) - 1][index] / 1000
        );
    }
    compare_batch(model, key, reading, &candidates, &reference);
    measure_final_layer(model, key, reading);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
fn calls() -> [usize; 2] {
    super::CALLS
        .each_ref()
        .map(|c| c.load(super::Ordering::Relaxed))
}

fn measure_final_layer(model: &Model, key: &str, reading: &str) {
    const ROUNDS: usize = 30;
    let ids = model
        .tokenizer
        .encode(&model.kana_prompt.build("", reading).unwrap());
    let (prefix, cache) = model
        .marker
        .as_ref()
        .and_then(|marker| marker.seed(&ids))
        .unwrap_or_default();
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    let before = calls();
    let [full, three, one] =
        model
            .decoder
            .final_layer_trials(key, &ids[prefix.len()..], cache, ROUNDS);
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    {
        // Reach QKV in block 12 once, then 3 projections per trial arm.
        // Each warmup also evaluates a single vocabulary row.
        let after = calls();
        let per_arm = 3 * (ROUNDS + 1);
        assert_eq!(
            [after[0] - before[0], after[1] - before[1]],
            [PROJECTIONS - 3 + 2 * per_arm, 3 + per_arm]
        );
    }
    let reference = std::slice::from_ref(&full);
    super::compare(key, "final three rows", reference, &[three]);
    super::compare(key, "final one row", reference, &[one]);
}

fn compare_batch(
    model: &Model,
    key: &str,
    reading: &str,
    candidates: &[String],
    reference: &[String],
) {
    const PAIRS: usize = 4;
    let scope = model.scoped("synthetic-profile", "kana");
    let ids = model
        .tokenizer
        .encode(&model.kana_prompt.build("", reading).unwrap());
    let mut lease = scope.acquire(ids, &|| false).unwrap();
    let entry = lease.entry.as_mut().unwrap();
    model
        .decoder
        .discard_tail(&mut entry.cache, entry.ids.len());
    let tokens: Vec<_> = candidates
        .iter()
        .map(|s| model.tokenizer.encode(s))
        .collect();
    let paths: Vec<_> = tokens
        .iter()
        .flat_map(|s| (1..=s.len()).map(|n| &s[..n]))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut times = [Vec::new(), Vec::new()];
    let mut baseline = Vec::new();
    let mut score_peak = 0f32;
    // Warm both arms once, then alternate which goes first.
    for pair in 0..=PAIRS {
        for arm in [pair % 2, 1 - pair % 2] {
            #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
            let before = calls();
            let start = Instant::now();
            let rows = if arm == 0 {
                model.decoder.serial_rows(&entry.cache, &paths)
            } else {
                model
                    .decoder
                    .branch_rows(&entry.cache, &paths, usize::MAX, None)
                    .0
            };
            let z = crate::logsumexp(&entry.logits);
            let partitions: Vec<_> = rows.iter().map(|row| crate::logsumexp(row)).collect();
            let scores: Vec<_> = tokens
                .iter()
                .map(|ids| {
                    let mut sum = entry.logits[ids[0]] - z;
                    for n in 1..=ids.len() {
                        let i = paths.binary_search(&&ids[..n]).unwrap();
                        let next = ids.get(n).copied().unwrap_or(model.tokenizer.eos);
                        sum += rows[i][next] - partitions[i];
                    }
                    sum
                })
                .collect();
            let elapsed = start.elapsed().as_micros();
            #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
            {
                let after = calls();
                let per_pass = PROJECTIONS + 1;
                assert_eq!(
                    [after[0] - before[0], after[1] - before[1]],
                    [[0, per_pass * paths.len()], [per_pass, 0]][arm]
                );
            }
            let mut order: Vec<_> = (0..tokens.len()).collect();
            order.sort_by(|&i, &j| scores[j].total_cmp(&scores[i]));
            assert!(order.iter().map(|&i| &candidates[i]).eq(reference));
            for (path, &score) in tokens.iter().zip(&scores) {
                let diff = (entry.likelihoods[path] - score).abs();
                assert!(diff < 0.02);
                score_peak = score_peak.max(diff);
            }
            if pair == 0 && arm == 0 {
                baseline = rows;
            } else if pair == 0 {
                super::compare(key, "branch batch", &baseline, &rows);
            } else {
                times[arm].push(elapsed);
            }
        }
    }
    for (limit, timeout) in [
        (1, None),
        (
            usize::MAX,
            Some(std::time::Duration::from_micros(BUDGET_US as u64)),
        ),
    ] {
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        let before = calls();
        let (rows, attempts, longest) =
            model
                .decoder
                .branch_rows(&entry.cache, &paths, limit, timeout);
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        {
            let after = calls();
            assert_eq!(
                [after[0] - before[0], after[1] - before[1]],
                [PROJECTIONS + 1, 0]
            );
        }
        if timeout.is_none() {
            assert_eq!(attempts, PROJECTIONS + 1);
        }
        super::compare(key, "resumed batch", &baseline, &rows);
        println!(
            "{key} paths={} batch_deadline={timeout:?} attempts={attempts} longest_us={}",
            paths.len(),
            longest.as_micros()
        );
    }
    let [serial, batch] = times.map(|mut t| {
        t.sort_unstable();
        t[PAIRS / 2 - 1]
    });
    println!("{key} paths={} pairs={PAIRS} serial_p50_us={serial} batch_p50_us={batch} max_score_diff={score_peak}",paths.len());
}

#[test]
#[ignore = "requires both public zenz fixtures"]
fn zenz_ranking_costs() {
    if std::env::var_os("TSUGU_RANK_PROFILE").is_none() {
        return;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
    assert_eq!(std::env::var("TSUGU_BACKEND").as_deref(), Ok("accelerate"));
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).unwrap()).unwrap();
        println!("{key} prepared_bytes={}", model.prepared_bytes());
        measure(&model, key, "にほん", &["日本", "二本", "にほん"]);
        measure(
            &model,
            key,
            "きょうはすしです",
            &[
                "今日は寿司です",
                "京は寿司です",
                "今日葉寿司です",
                "京葉寿司です",
                "今日はすしです",
            ],
        );
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        {
            let mut model = model;
            assert!(model.marker.is_none());
            let before = calls();
            let start = Instant::now();
            model.marker = model
                .decoder
                .marker_snapshot(model.tokenizer.encode(crate::KANA_START));
            println!("{key} marker_setup_us={}", start.elapsed().as_micros());
            assert!(model.marker.is_some());
            crate::cpu_probe::compare_marker(key, model, false);
            // Setup ends after the last QKV. Two readings, two arms and
            // 21 trials including warmup each require a full batched pass.
            let total = 2 * 2 * 21;
            let after = calls();
            assert_eq!(
                [after[0] - before[0], after[1] - before[1]],
                [PROJECTIONS - 3 + total * PROJECTIONS, total]
            );
        }
    }
}
