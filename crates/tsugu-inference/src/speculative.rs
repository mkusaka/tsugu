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
    lookup_ids(model, model.tokenizer.encode(prompt), limit, min_match, "")
}

fn lookup_ids(
    model: &Model,
    mut history: Vec<usize>,
    limit: usize,
    min_match: usize,
    suffix: &str,
) -> Result<(String, Stats)> {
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
    let mut output = String::new();
    let mut pending = String::new();
    let mut bytes = Vec::new();
    // Apply the same UTF-8 and suffix checks to both the seed token
    // and each accepted proposal, before starting another verification.
    let mut stop = |id: usize| -> Result<bool> {
        let piece = &model.tokenizer.pieces[id];
        if model.tokenizer.fim.is_some_and(|m| m.contains(&id)) || piece.is_empty() {
            return Ok(true);
        }
        bytes.extend_from_slice(piece);
        match std::str::from_utf8(&bytes) {
            Ok(chunk) => {
                let done = crate::emit_before_suffix(&mut pending, chunk, suffix, &mut |s| {
                    output.push_str(s)
                });
                bytes.clear();
                Ok(done)
            }
            Err(error) if error.error_len().is_none() => Ok(false),
            Err(_) => Err("invalid text".into()),
        }
    };
    'generate: while history.len() < start + limit && next != model.tokenizer.eos {
        let old = history.len();
        history.push(next);
        if stop(next)? || history.len() == start + limit {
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
            if stop(target)? {
                break 'generate;
            }
        }
    }
    Ok((output, stats))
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

#[cfg(feature = "probes")]
#[test]
#[ignore = "manual Qwen FIM prompt lookup comparison"]
fn real_fim_lookup() {
    use std::time::Instant;
    if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
        return;
    }
    let model = Model::load(std::env::var_os("TSUGU_MODEL").unwrap()).unwrap();
    let [pre, suf, mid] = model.tokenizer.fim.unwrap();
    let cases = [
        ("rust", "fn add(a: i32, b: i32) -> i32 {\n    ", "\n}\n"),
        ("python", "def square(x):\n    return x * x\n\ndef cube(x):\n    ", "\n\nassert cube(3) == 27"),
        ("typescript", "const ids = items.map(item => item.id);\nconst names = items.map(item => item.", ");\nconsole.log(names);"),
        ("go", "func add(a int, b int) int {\n    return a + b\n}\n\nfunc sub(a int, b int) int {\n    ", "\n}\n"),
    ];
    for (id, prefix, suffix) in cases {
        let mut stats = [Stats::default(), Stats::default()];
        let mut times = [vec![], vec![], vec![]];
        for trial in 0..3 {
            let mut text = [String::new(), String::new(), String::new()];
            for offset in 0..3 {
                let arm = (trial + offset) % 3;
                let now = Instant::now();
                if arm == 0 {
                    text[0] = model.complete(prefix, suffix, 12, &|| false).unwrap();
                } else {
                    let mut ids = vec![pre];
                    ids.extend(model.tokenizer.encode(prefix));
                    ids.push(suf);
                    ids.extend(model.tokenizer.encode(suffix));
                    ids.push(mid);
                    (text[arm], stats[arm - 1]) = lookup_ids(&model, ids, 12, arm, suffix).unwrap();
                }
                times[arm].push(now.elapsed().as_micros());
            }
            println!("id={id} trial={trial} elapsed_us={times:?} {stats:?}");
            if id == "rust" {
                assert_eq!(text[0], "a + b");
            }
            assert_eq!(text[0], text[1]);
            assert_eq!(text[0], text[2]);
        }
    }
}
