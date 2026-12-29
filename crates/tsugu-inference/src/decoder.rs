use super::{
    gguf::{File, Matrix},
    Result,
};

struct Linear {
    weight: Matrix,
    bias: Option<Vec<f32>>,
}
impl Linear {
    fn new(file: &mut File, key: &str, n: usize, m: usize, bias: bool) -> Result<Self> {
        let weight = file.matrix(&format!("{key}.weight"), n, m)?;
        let bias = if bias {
            Some(file.vector(&format!("{key}.bias"), m)?)
        } else {
            None
        };
        Ok(Self { weight, bias })
    }
    fn batch(&self, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
        let mut y = self.weight.batch(x);
        if let Some(b) = &self.bias {
            for token in &mut y {
                add(token, b);
            }
        }
        y
    }
}
fn add(x: &mut [f32], y: &[f32]) {
    for (a, b) in x.iter_mut().zip(y) {
        *a += b;
    }
}

struct Norm {
    weight: Vec<f32>,
    bias: Option<Vec<f32>>,
    epsilon: f32,
}
impl Norm {
    fn new(file: &mut File, key: &str, n: usize, layer_norm: bool, epsilon: f32) -> Result<Self> {
        let weight = file.vector(&format!("{key}.weight"), n)?;
        let bias = if layer_norm {
            Some(file.vector(&format!("{key}.bias"), n)?)
        } else {
            None
        };
        Ok(Self {
            weight,
            bias,
            epsilon,
        })
    }
    fn run(&self, x: &[f32]) -> Vec<f32> {
        let n = x.len() as f32;
        let mean = if self.bias.is_some() {
            x.iter().sum::<f32>() / n
        } else {
            0.0
        };
        let variance = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
        let scale = (variance + self.epsilon).sqrt().recip();
        let mut y: Vec<_> = x
            .iter()
            .zip(&self.weight)
            .map(|(v, w)| (v - mean) * scale * w)
            .collect();
        if let Some(b) = &self.bias {
            add(&mut y, b);
        }
        y
    }
}
enum Attention {
    Packed(Linear),
    Separate(Box<[Linear; 3]>),
}
struct Block {
    pre: Norm,
    qkv: Attention,
    out: Linear,
    post: Norm,
    up: Linear,
    gate: Option<Linear>,
    down: Linear,
}

#[derive(Default)]
struct LayerCache {
    k: Vec<f32>,
    v: Vec<f32>,
}

#[derive(Default)]
pub(crate) struct Cache {
    layers: Vec<LayerCache>,
    scores: Vec<f32>,
    len: usize,
}
impl Cache {
    pub(crate) fn allocated(&self) -> usize {
        self.layers
            .iter()
            .map(|layer| layer.k.capacity() + layer.v.capacity())
            .sum::<usize>()
            * 4
    }
    pub(crate) fn rewind(&mut self, n: usize) {
        if self.len <= n {
            return;
        }
        for layer in &mut self.layers {
            layer.k.truncate(layer.k.len() / self.len * n);
            layer.v.truncate(layer.v.len() / self.len * n);
        }
        self.len = n;
    }
}

pub(crate) struct Decoder {
    pub(crate) window: usize,
    token: Matrix,
    position: Option<Matrix>,
    blocks: Vec<Block>,
    norm: Norm,
    output: Matrix,
    dim: usize,
    head: usize,
    groups: usize,
    frequencies: Vec<f32>,
}

impl Decoder {
    // A cancellation can occur between layers. Each layer may then have
    // a different physical length, so trim using the known KV head width.
    pub(crate) fn rollback(&self, cache: &mut Cache, n: usize) {
        let len = n * (self.dim / self.groups);
        for layer in &mut cache.layers {
            layer.k.truncate(len);
            layer.v.truncate(len);
        }
        cache.len = n;
    }
    pub(crate) fn new(file: &mut File, vocab: usize) -> Result<Self> {
        let arch = file
            .strings
            .get("general.architecture")
            .ok_or("missing architecture")?
            .clone();
        let gpt = match arch.as_str() {
            "gpt2" => true,
            "qwen2" => false,
            _ => return Err("expected gpt2 or qwen2".into()),
        };
        let n = file.number(&format!("{arch}.embedding_length"))?;
        let heads = file.number(&format!("{arch}.attention.head_count"))?;
        let kv = if gpt {
            heads
        } else {
            file.number("qwen2.attention.head_count_kv")?
        };
        let depth = file.number(&format!("{arch}.block_count"))?;
        let ff = file.number(&format!("{arch}.feed_forward_length"))?;
        let context = file.number(&format!("{arch}.context_length"))?;
        if n > 16384
            || depth > 128
            || ff > 131072
            || n % heads != 0
            || heads % kv != 0
            || (!gpt && (n / heads) % 2 != 0)
        {
            return Err("invalid attention dimensions".into());
        }
        let head = n / heads;
        let groups = heads / kv;
        let epsilon = if gpt {
            file.float("gpt2.attention.layer_norm_epsilon", 1e-5)
        } else {
            file.float("qwen2.attention.layer_norm_rms_epsilon", 1e-6)
        };
        let theta = file.float("qwen2.rope.freq_base", 1_000_000.0);
        if !(epsilon.is_finite() && theta.is_finite() && epsilon > 0.0 && theta > 0.0) {
            return Err("invalid model constants".into());
        }
        let frequencies = (0..head / 2)
            .map(|i| theta.powf(-2.0 * i as f32 / head as f32))
            .collect();
        let token = file.matrix("token_embd.weight", n, vocab)?;
        let position = if gpt {
            Some(file.matrix("position_embd.weight", n, context)?)
        } else {
            None
        };
        let norm = Norm::new(file, "output_norm", n, gpt, epsilon)?;
        let output = if file.has("output.weight") {
            file.matrix("output.weight", n, vocab)?
        } else {
            token.clone()
        };
        let mut blocks = Vec::new();
        for i in 0..depth {
            let key = |name: &str| format!("blk.{i}.{name}");
            let qkv = if gpt {
                Attention::Packed(Linear::new(file, &key("attn_qkv"), n, 3 * n, true)?)
            } else {
                Attention::Separate(Box::new([
                    Linear::new(file, &key("attn_q"), n, n, true)?,
                    Linear::new(file, &key("attn_k"), n, kv * head, true)?,
                    Linear::new(file, &key("attn_v"), n, kv * head, true)?,
                ]))
            };
            blocks.push(Block {
                pre: Norm::new(file, &key("attn_norm"), n, gpt, epsilon)?,
                qkv,
                out: Linear::new(file, &key("attn_output"), n, n, gpt)?,
                post: Norm::new(file, &key("ffn_norm"), n, gpt, epsilon)?,
                up: Linear::new(file, &key("ffn_up"), n, ff, gpt)?,
                gate: if gpt {
                    None
                } else {
                    Some(Linear::new(file, &key("ffn_gate"), n, ff, false)?)
                },
                down: Linear::new(file, &key("ffn_down"), ff, n, gpt)?,
            });
        }
        // Bound the per-request KV cache to 256 MiB even for huge context metadata.
        let window = context
            .min((256 << 20) / (8 * depth * (n / groups)))
            .min(8192);
        if window < 2 {
            return Err("insufficient context capacity".into());
        }
        Ok(Self {
            window,
            token,
            position,
            blocks,
            norm,
            output,
            dim: n,
            head,
            groups,
            frequencies,
        })
    }

    fn rotate(&self, x: &mut [f32], offset: usize) {
        for h in x.chunks_exact_mut(self.head) {
            let (a, b) = h.split_at_mut(self.head / 2);
            for ((l, r), freq) in a.iter_mut().zip(b).zip(&self.frequencies) {
                let (s, c) = (offset as f32 * freq).sin_cos();
                (*l, *r) = (*l * c - *r * s, *l * s + *r * c);
            }
        }
    }

    fn attention(&self, q: &mut [f32], cache: &LayerCache, scores: &mut Vec<f32>) {
        let width = self.dim / self.groups;
        let scale = (self.head as f32).sqrt().recip();
        for (index, h) in q.chunks_exact_mut(self.head).enumerate() {
            let start = (index / self.groups) * self.head;
            let range = start..start + self.head;
            scores.clear();
            for key in cache.k.chunks_exact(width) {
                scores.push(
                    h.iter()
                        .zip(&key[range.clone()])
                        .map(|(a, b)| a * b)
                        .sum::<f32>()
                        * scale,
                );
            }
            let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let mut sum = 0.0;
            for v in scores.iter_mut() {
                *v = (*v - max).exp();
                sum += *v;
            }
            h.fill(0.0);
            for (v, a) in cache.v.chunks_exact(width).zip(scores.iter()) {
                let weight = a / sum;
                for (out, val) in h.iter_mut().zip(&v[range.clone()]) {
                    *out += weight * val;
                }
            }
        }
    }

    pub(crate) fn step(
        &self,
        id: usize,
        cache: &mut Cache,
        logits: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        self.batch(&[id], cache, logits, cancel)
    }

    pub(crate) fn batch(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        logits: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        if ids.is_empty() || cache.len + ids.len() > self.window {
            return Err("invalid context length".into());
        }
        cache
            .layers
            .resize_with(self.blocks.len(), LayerCache::default);
        let mut x: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let mut x = self.token.row(id);
                if let Some(pos) = &self.position {
                    add(&mut x, &pos.row(cache.len + i));
                }
                x
            })
            .collect();
        for (block, layer) in self.blocks.iter().zip(&mut cache.layers) {
            if cancel() {
                return Err("cancelled".into());
            }
            let norm: Vec<_> = x.iter().map(|v| block.pre.run(v)).collect();
            // Process positions in order. Only previous and current keys are
            // visible to a query, just as in the one-token decoding path.
            let q = match &block.qkv {
                Attention::Packed(w) => {
                    let mut packed = w.batch(&norm);
                    for y in &mut packed {
                        layer.k.extend_from_slice(&y[self.dim..2 * self.dim]);
                        layer.v.extend_from_slice(&y[2 * self.dim..]);
                        y.truncate(self.dim);
                        self.attention(y, layer, &mut cache.scores);
                    }
                    packed
                }
                Attention::Separate(weights) => {
                    let mut queries = weights[0].batch(&norm);
                    let keys = weights[1].batch(&norm);
                    let values = weights[2].batch(&norm);
                    for (i, ((q, mut k), v)) in queries.iter_mut().zip(keys).zip(values).enumerate()
                    {
                        self.rotate(q, cache.len + i);
                        self.rotate(&mut k, cache.len + i);
                        layer.k.extend(k);
                        layer.v.extend(v);
                        self.attention(q, layer, &mut cache.scores);
                    }
                    queries
                }
            };
            if cancel() {
                return Err("cancelled".into());
            }
            for (v, out) in x.iter_mut().zip(block.out.batch(&q)) {
                add(v, &out);
            }
            let post: Vec<_> = x.iter().map(|v| block.post.run(v)).collect();
            let mut ff = block.up.batch(&post);
            if let Some(gate) = &block.gate {
                for (v, g) in ff
                    .iter_mut()
                    .flatten()
                    .zip(gate.batch(&post).into_iter().flatten())
                {
                    *v *= g / (1.0 + (-g).exp());
                }
            } else {
                for v in ff.iter_mut().flatten() {
                    let a = *v;
                    *v = 0.5 * a * (1.0 + (0.797_884_6 * (a + 0.044715 * a * a * a)).tanh());
                }
            }
            if cancel() {
                return Err("cancelled".into());
            }
            for (v, out) in x.iter_mut().zip(block.down.batch(&ff)) {
                add(v, &out);
            }
        }
        cache.len += ids.len();
        if !logits {
            return Ok(Vec::new());
        }
        if cancel() {
            return Err("cancelled".into());
        }
        let scores = self.output.mul(&self.norm.run(x.last().unwrap()));
        if scores.iter().any(|v| !v.is_finite()) {
            return Err("invalid logits".into());
        }
        Ok(scores)
    }
}
