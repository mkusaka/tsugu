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
fn draft(history: &[usize], max: usize) -> &[usize] {
    for n in (1..=history.len().min(8)).rev() {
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
        proposals.extend_from_slice(draft(&history, (start + limit - history.len()).min(3)));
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
