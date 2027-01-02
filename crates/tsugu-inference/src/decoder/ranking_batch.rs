//! Trial algorithm for the zenz fixture only. No cancellation or resumption.
use super::{add, Attention, Cache, Decoder, FeedProgress};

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
    pub(crate) fn branch_rows(&self, prompt: &Cache, paths: &[&[usize]]) -> Vec<Vec<f32>> {
        let mut x = paths
            .iter()
            .map(|path| self.embedding(*path.last().unwrap(), prompt.len + path.len() - 1))
            .collect::<Vec<_>>();
        let mut norm = vec![vec![]; x.len()];
        let mut scores = Vec::new();
        for (block, initial) in self.blocks.iter().zip(&prompt.layers) {
            block.pre.batch_into(&x, &mut norm);
            let Attention::Packed(projection) = &block.qkv else {
                panic!("expected zenz QKV")
            };
            let mut qs = projection.batch(&norm);
            let mut layer = initial.clone();
            let mut previous: &[usize] = &[];
            for (q, &path) in qs.iter_mut().zip(paths) {
                let depth = path.len() - 1;
                assert!(previous.starts_with(&path[..depth]));
                previous = path;
                let start = (prompt.len + depth) * self.dim;
                layer.k.truncate(start);
                layer.v.truncate(start);
                layer.k.extend_from_slice(&q[self.dim..2 * self.dim]);
                layer.v.extend_from_slice(&q[2 * self.dim..]);
                q.truncate(self.dim);
                self.attention(q, &layer, &mut scores);
            }
            for (v, out) in x.iter_mut().zip(block.out.batch(&qs)) {
                add(v, &out);
            }
            block.post.batch_into(&x, &mut norm);
            let down = block
                .feed
                .run(&norm, &|| false, &mut FeedProgress::default())
                .unwrap();
            for (v, out) in x.iter_mut().zip(down) {
                add(v, &out);
            }
        }
        self.norm.batch_into(&x, &mut norm);
        self.output.batch(&norm)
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
    let rows = decoder.branch_rows(&cache, paths);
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
