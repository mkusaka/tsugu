//! Trial algorithm for the zenz fixture only.
use super::{Cache, Decoder, SharedRows, Stage};
use std::cell::Cell;
use std::time::{Duration, Instant};

impl Decoder {
    pub(crate) fn serial_rows(&self, prompt: &Cache, paths: &[&[usize]]) -> Vec<Vec<f32>> {
        let mut cache = Cache {
            len: prompt.len,
            layers: prompt.layers.clone(),
            ..Cache::default()
        };
        paths
            .iter()
            .map(|path| {
                cache.rewind(prompt.len + path.len() - 1);
                self.step(*path.last().unwrap(), &mut cache, true, &|| false)
                    .unwrap()
            })
            .collect()
    }

    // Each distinct nonempty prefix occurs exactly once in lexicographic
    // order. Its parent is therefore a prefix of the previous row. Evaluate
    // projections together but expose only ancestors to each attention query.
    pub(crate) fn branch_rows(
        &self,
        prompt: &Cache,
        paths: &[&[usize]],
        budget: usize,
        timeout: Option<Duration>,
    ) -> (Vec<Vec<f32>>, usize, Duration) {
        assert!(self.position.is_some() && budget > 0);
        // Keep this private cache only for retries of this exact tile.
        // Branch KV lengths do not represent a linear prompt after decoding.
        let mut cache = Cache {
            len: prompt.len,
            layers: prompt.layers.clone(),
            checkpoint: true,
            ..Cache::default()
        };
        let mut previous: &[usize] = &[];
        let mut ids = Vec::with_capacity(paths.len());
        for &path in paths {
            let (&id, parent) = path.split_last().unwrap();
            assert!(previous.starts_with(parent));
            previous = path;
            ids.push(id);
            cache.branch_depths.push(parent.len());
        }
        let projections = self.blocks.len() * 4 + 1;
        let mut completed = 0;
        let mut longest = Duration::ZERO;
        for attempt in 1..=projections + 1 {
            let start = Instant::now();
            let count = Cell::new(0);
            let cancel = || {
                if count.get() >= budget || timeout.is_some_and(|d| start.elapsed() >= d) {
                    return true;
                }
                count.set(count.get() + 1);
                false
            };
            let result = self.hidden(&ids, &mut cache, ids.len(), &cancel);
            let output = match result {
                Err(e) => {
                    assert_eq!(e, "cancelled");
                    None
                }
                Ok(rows) if cancel() => {
                    cache.len = prompt.len;
                    cache.save(
                        &ids,
                        self.blocks.len(),
                        Stage::Start,
                        rows,
                        SharedRows::default(),
                    );
                    None
                }
                Ok(rows) => {
                    let mut norm = vec![vec![]; rows.len()];
                    self.norm.batch_into(&rows, &mut norm);
                    Some(self.output.batch(&norm))
                }
            };
            completed += count.get();
            longest = longest.max(start.elapsed());
            if let Some(rows) = output {
                assert_eq!(completed, projections);
                return (rows, attempt, longest);
            }
        }
        panic!("ranking batch made no progress");
    }
}

#[test]
fn adjacent_siblings_cannot_attend_to_each_other() {
    use crate::gguf::{File, Source};
    let mut file = File::parse(crate::probes::tiny_gguf(false).into()).unwrap();
    // The default tiny fixture has identical embeddings and zero attention.
    for (name, rows) in [
        ("token_embd.weight", 256),
        ("blk.0.attn_qkv.weight", 12),
        ("blk.0.attn_output.weight", 4),
    ] {
        file.matrix(name, 4, rows).unwrap();
        let data: Vec<_> = (0..4 * rows)
            .flat_map(|i| {
                let value = ((i * i + 3 * i) % 29) as f32 / 29.0 - 0.5;
                value.to_le_bytes()
            })
            .collect();
        file.insert_dense(name.into(), Source::Memory(data.into()), 0, 0, rows, 4)
            .unwrap();
    }
    let decoder = Decoder::new(&mut file, 256).unwrap();
    let mut cache = Cache::default();
    decoder.batch(&[8, 9], &mut cache, true, &|| false).unwrap();
    let paths: &[&[usize]] = &[&[1], &[1, 2], &[1, 2, 3], &[1, 3], &[3], &[3, 2]];
    let (rows, attempts, _) = decoder.branch_rows(&cache, paths, 1, None);
    assert_eq!(attempts, 5);
    assert_ne!(rows[1], rows[5]);
    for (row, path) in rows.iter().zip(paths) {
        let ids = [&[8, 9][..], *path].concat();
        let expected = decoder
            .batch(&ids, &mut Cache::default(), true, &|| false)
            .unwrap();
        assert_eq!(row.len(), expected.len());
        assert!(row.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5));
    }
}
