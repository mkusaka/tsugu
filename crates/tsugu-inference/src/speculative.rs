//! Experiment only. A batch may have a different floating-point reduction
//! order from scalar decoding, so this path is deliberately excluded from
//! production until differential coverage and hardware timings justify it.
use super::{Cache, Model, Result};

#[derive(Debug, Default)]
pub(crate) struct Stats {
    pub(crate) passes: usize,
    pub(crate) accepted: usize,
    pub(crate) rejected: usize,
}

// Find a recent matching n-gram and copy up to three following tokens.
fn draft(history: &[usize], max: usize, min_match: usize) -> &[usize] {
    for n in (min_match..=history.len().min(8)).rev() {
        let suffix = &history[history.len() - n..];
        if let Some(start) = history[..history.len() - 1]
            .windows(n)
            .rposition(|s| s == suffix)
        {
            let pos = start + n;
            return &history[pos..(pos + max).min(history.len())];
        }
    }
    &[]
}

pub(crate) fn decode(model: &Model, prompt: &str, limit: usize) -> Result<(String, Stats)> {
    lookup(model, prompt, limit, 1)
}

fn lookup(model: &Model, prompt: &str, limit: usize, min_match: usize) -> Result<(String, Stats)> {
    let mut history = model.tokenizer.encode(prompt);
    let mut cache = Cache::default();
    let scores = model
        .scoped("", "")
        .prefill(&history, &mut cache, &|| false)?;
    let mut next = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0;
    let start = history.len();
    let mut stats = Stats::default();
    while history.len() < start + limit && next != model.tokenizer.eos {
        let old = history.len();
        history.push(next);
        if history.len() == start + limit {
            break;
        }
        let mut proposals = vec![next];
        proposals.extend_from_slice(draft(
            &history,
            (start + limit - history.len()).min(3),
            min_match,
        ));
        let actual = model.decoder.verify(&proposals, &mut cache)?;
        stats.passes += 1;
        for (i, &target) in actual.iter().enumerate() {
            next = target;
            if i + 1 == proposals.len() {
                break;
            }
            if target != proposals[i + 1] || target == model.tokenizer.eos {
                stats.rejected += proposals.len() - i - 1;
                cache.rewind(old + i + 1);
                break;
            }
            history.push(target);
            stats.accepted += 1;
        }
    }
    let bytes = history[start..]
        .iter()
        .flat_map(|&id| model.tokenizer.pieces[id].iter().copied())
        .collect();
    Ok((String::from_utf8(bytes).map_err(|_| "invalid text")?, stats))
}

#[cfg(feature = "probes")]
#[test]
#[ignore = "manual prompt lookup comparison on code and kana"]
fn real_prompt_lookup() {
    use std::time::Instant;
    let Some(path) = std::env::var_os("TSUGU_KANA_CASES") else {
        return;
    };
    let cases = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        cases.lines().next(),
        Some("id\tgroup\tcontext\treading\texpected")
    );
    assert!(cases.lines().count() > 1);
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2", "TSUGU_MODEL"] {
        let model = Model::load(std::env::var_os(key).unwrap()).unwrap();
        let mut prompts: Vec<(String, String, usize)> = Vec::new();
        if key == "TSUGU_MODEL" {
            for (id, text) in [
                ("rust", "fn add(a: i32, b: i32) -> i32 {\n    "),
                ("python", "def square(x):\n    return x * x\n\ndef cube(x):\n    "),
                ("typescript", "const ids = items.map(item => item.id);\nconst names = items.map(item => item."),
                ("go", "func add(a int, b int) int {\n    return a + b\n}\n\nfunc sub(a int, b int) int {\n    "),
            ] {
                prompts.push((id.to_owned(), text.to_owned(), 12));
            }
        } else {
            for line in cases.lines().skip(1) {
                let fields: Vec<_> = line.split('\t').collect();
                assert_eq!(fields.len(), 5);
                prompts.push((
                    fields[0].to_owned(),
                    model.kana_prompt.build(fields[2], fields[3]).unwrap(),
                    24,
                ));
            }
        }
        for (trial, (id, prompt, limit)) in prompts.into_iter().enumerate() {
            // Rotate which arm runs first. Each starts without cached KV.
            let mut times = [0; 3];
            let mut text = [String::new(), String::new(), String::new()];
            let mut stats = [Stats::default(), Stats::default()];
            for offset in 0..3 {
                let arm = (trial + offset) % 3;
                let now = Instant::now();
                if arm == 0 {
                    text[0] = model.complete(&prompt, "", limit, &|| false).unwrap();
                } else {
                    (text[arm], stats[arm - 1]) = lookup(&model, &prompt, limit, arm).unwrap();
                }
                times[arm] = now.elapsed().as_micros();
            }
            println!("{key} id={id} elapsed_us={times:?} {stats:?}");
            assert_eq!(text[0], text[1]);
            assert_eq!(text[0], text[2]);
        }
    }
}
