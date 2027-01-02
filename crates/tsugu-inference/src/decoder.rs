#[cfg(all(test, feature = "probes"))]
mod ranking_batch;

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

// One dispatch to the existing pool for independent projections. Keep
// bias additions and all reductions within the original projection kernels.
fn together<A: Send, B: Send>(
    parallel: bool,
    left: impl FnOnce() -> A + Send,
    right: impl FnOnce() -> B + Send,
) -> (A, B) {
    if parallel {
        rayon::join(left, right)
    } else {
        (left(), right())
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
        let mut y = Vec::with_capacity(x.len());
        self.run_into(x, &mut y);
        y
    }
    fn run_into(&self, x: &[f32], y: &mut Vec<f32>) {
        let n = x.len() as f32;
        let mean = if self.bias.is_some() {
            x.iter().sum::<f32>() / n
        } else {
            0.0
        };
        let variance = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
        let scale = (variance + self.epsilon).sqrt().recip();
        y.clear();
        y.extend(
            x.iter()
                .zip(&self.weight)
                .map(|(v, w)| (v - mean) * scale * w),
        );
        if let Some(b) = &self.bias {
            add(y, b);
        }
    }
    fn batch_into(&self, x: &[Vec<f32>], out: &mut [Vec<f32>]) {
        debug_assert_eq!(x.len(), out.len());
        for (input, result) in x.iter().zip(out) {
            self.run_into(input, result);
        }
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
    feed: FeedForward,
}

impl Block {
    fn prepared_tail(&self) -> bool {
        let FeedForward::Dense(expert) = &self.feed else {
            return false;
        };
        self.out.weight.prepared_cpu()
            && expert.up.weight.prepared_cpu()
            && expert.down.weight.prepared_cpu()
            && expert.gate.as_ref().is_none_or(|g| g.weight.prepared_cpu())
    }
    fn prepared_gpt(&self) -> bool {
        matches!(&self.qkv, Attention::Packed(w) if w.weight.prepared_cpu()) && self.prepared_tail()
    }
}

struct Expert {
    up: Linear,
    gate: Option<Linear>,
    down: Linear,
}

impl Expert {
    fn new(file: &mut File, key: &str, n: usize, width: usize, gpt: bool) -> Result<Self> {
        if width > 131072 {
            return Err("invalid expert width".into());
        }
        Ok(Self {
            up: Linear::new(file, &format!("{key}.ffn_up"), n, width, gpt)?,
            gate: if gpt {
                None
            } else {
                Some(Linear::new(
                    file,
                    &format!("{key}.ffn_gate"),
                    n,
                    width,
                    false,
                )?)
            },
            down: Linear::new(file, &format!("{key}.ffn_down"), width, n, gpt)?,
        })
    }
    fn activate(&self, post: &[Vec<f32>]) -> Vec<Vec<f32>> {
        if let Some(gate) = &self.gate {
            let (mut ff, gates) = together(
                self.up.weight.resident_cpu()
                    && gate.weight.resident_cpu()
                    && rayon::current_num_threads() > 1,
                || self.up.batch(post),
                || gate.batch(post),
            );
            for (v, g) in ff.iter_mut().flatten().zip(gates.into_iter().flatten()) {
                *v *= g / (1.0 + (-g).exp());
            }
            ff
        } else {
            let mut ff = self.up.batch(post);
            for v in ff.iter_mut().flatten() {
                let a = *v;
                *v = 0.5 * a * (1.0 + (0.797_884_6 * (a + 0.044715 * a * a * a)).tanh());
            }
            ff
        }
    }
    fn run(
        &self,
        post: &[Vec<f32>],
        cancel: &dyn Fn() -> bool,
        activated: &mut Option<Vec<Vec<f32>>>,
    ) -> Result<Vec<Vec<f32>>> {
        if activated.is_none() {
            if cancel() {
                return Err("cancelled".into());
            }
            *activated = Some(self.activate(post));
        }
        if cancel() {
            return Err("cancelled".into());
        }
        Ok(self.down.batch(&activated.take().unwrap()))
    }
}

struct Mixture {
    router: Matrix,
    experts: Vec<Expert>,
    k: usize,
    normalize: bool,
    shared: Expert,
    shared_gate: Matrix,
}
// A pending activation belongs to the shared (or dense) projection until
// sparse output exists, then to the last unconsumed route for that token.
#[derive(Default)]
struct FeedProgress {
    activation: Option<Vec<Vec<f32>>>,
    sparse: Option<SparseProgress>,
}

struct SparseProgress {
    output: Vec<Vec<f32>>,
    token: usize,
    routes: Vec<(usize, f32)>,
}

enum FeedForward {
    Dense(Box<Expert>),
    Sparse(Box<Mixture>),
}

fn select_experts(logits: &[f32], k: usize, normalize: bool) -> Vec<(usize, f32)> {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut weights: Vec<_> = logits
        .iter()
        .enumerate()
        .map(|(i, v)| (i, (v - max).exp()))
        .collect();
    weights.sort_by(|a, b| b.1.total_cmp(&a.1));
    let count = if normalize { k } else { weights.len() };
    let denominator = weights[..count].iter().map(|p| p.1).sum::<f32>();
    weights.truncate(k);
    for (_, weight) in &mut weights {
        *weight /= denominator;
    }
    weights
}

impl FeedForward {
    fn new(file: &mut File, key: &str, n: usize, ff: usize, gpt: bool) -> Result<Self> {
        let router = format!("{key}.router.weight");
        if !file.has(&router) {
            return Ok(Self::Dense(Box::new(Expert::new(file, key, n, ff, gpt)?)));
        }
        let count = file.number("num_experts")?;
        let k = file.number("num_experts_per_tok")?;
        let width = file.number("moe_intermediate_size")?;
        let shared = file.number("shared_expert_intermediate_size")?;
        if count > 512 || k > count || gpt {
            return Err("unsupported expert configuration".into());
        }
        let experts = (0..count)
            .map(|i| Expert::new(file, &format!("{key}.expert.{i}"), n, width, false))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self::Sparse(Box::new(Mixture {
            router: file.matrix(&router, n, count)?,
            experts,
            k,
            normalize: file.numbers.get("norm_topk_prob") == Some(&1),
            shared: Expert::new(file, &format!("{key}.shared"), n, shared, false)?,
            shared_gate: file.matrix(&format!("{key}.shared_router.weight"), n, 1)?,
        })))
    }
    fn run(
        &self,
        x: &[Vec<f32>],
        cancel: &dyn Fn() -> bool,
        progress: &mut FeedProgress,
    ) -> Result<Vec<Vec<f32>>> {
        match self {
            Self::Dense(l) => l.run(x, cancel, &mut progress.activation),
            Self::Sparse(m) => {
                if progress.sparse.is_none() {
                    let output = m.shared.run(x, cancel, &mut progress.activation)?;
                    progress.sparse = Some(SparseProgress {
                        output,
                        token: 0,
                        routes: Vec::new(),
                    });
                }
                let state = progress.sparse.as_mut().unwrap();
                while state.token < x.len() {
                    let token = &x[state.token];
                    let y = &mut state.output[state.token];
                    if state.routes.is_empty() {
                        if cancel() {
                            return Err("cancelled".into());
                        }
                        let gate = 1.0 / (1.0 + (-m.shared_gate.mul(token)[0]).exp());
                        for v in y.iter_mut() {
                            *v *= gate;
                        }
                        // Pop only after a complete down projection. Reverse
                        // once to preserve the original descending sum order.
                        state.routes = select_experts(&m.router.mul(token), m.k, m.normalize);
                        state.routes.reverse();
                    }
                    while let Some(&(idx, weight)) = state.routes.last() {
                        let values = m.experts[idx].run(
                            std::slice::from_ref(token),
                            cancel,
                            &mut progress.activation,
                        )?;
                        for (v, a) in y.iter_mut().zip(&values[0]) {
                            *v += weight * a;
                        }
                        state.routes.pop();
                    }
                    state.token += 1;
                }
                Ok(progress.sparse.take().unwrap().output)
            }
        }
    }
}

#[derive(Clone, Default)]
struct LayerCache {
    k: Vec<f32>,
    v: Vec<f32>,
}

// Only scoped requests retain interrupted tiles. Every stage
// except Start has appended this layer's keys and values exactly once.
enum Stage {
    Start,
    AttentionOutput(Vec<Vec<f32>>),
    Feed(FeedProgress),
    Projection(Vec<f32>),
}

// On an edited GPT-2 prompt, the first rows of x may already contain
// residuals from a later layer. Only the changed suffix needs to catch
// up. Attention can be one stage ahead of the feed-forward network.
#[derive(Clone, Copy, Default)]
struct SharedRows {
    len: usize,
    attention_layers: usize,
    feed_layers: usize,
}

impl SharedRows {
    fn keys(self, layer: usize) -> usize {
        if layer < self.attention_layers {
            self.len
        } else {
            0
        }
    }
}

struct Pending {
    shared: SharedRows,
    ids: Vec<usize>,
    layer: usize,
    stage: Stage,
    x: Vec<Vec<f32>>,
}

#[derive(Default)]
pub(crate) struct Cache {
    // Only the isolated ranking experiment uses a non-linear tile.
    #[cfg(all(test, feature = "probes"))]
    branch_depths: Vec<usize>,
    pub(crate) checkpoint: bool,
    pending: Option<Pending>,
    layers: Vec<LayerCache>,
    scores: Vec<f32>,
    pub(crate) len: usize,
}
impl Cache {
    pub(crate) fn interrupted(&self) -> bool {
        self.pending.is_some()
    }

    fn save(
        &mut self,
        ids: &[usize],
        layer: usize,
        stage: Stage,
        x: Vec<Vec<f32>>,
        shared: SharedRows,
    ) {
        if self.checkpoint && (layer > 0 || shared.len > 0 || !matches!(stage, Stage::Start)) {
            self.pending = Some(Pending {
                shared,
                ids: ids.to_vec(),
                layer,
                stage,
                x,
            });
        }
    }

    pub(crate) fn allocated(&self) -> usize {
        self.layers
            .iter()
            .map(|layer| layer.k.capacity() + layer.v.capacity())
            .sum::<usize>()
            * 4
            + self.pending.as_ref().map_or(0, |p| {
                let bytes = |rows: &Vec<Vec<f32>>| {
                    rows.capacity() * size_of::<Vec<f32>>()
                        + rows.iter().map(|row| row.capacity()).sum::<usize>() * size_of::<f32>()
                };
                let scratch = match &p.stage {
                    Stage::Start => 0,
                    Stage::Projection(scores) => scores.capacity() * size_of::<f32>(),
                    Stage::AttentionOutput(q) => bytes(q),
                    Stage::Feed(progress) => {
                        progress.activation.as_ref().map_or(0, bytes)
                            + progress.sparse.as_ref().map_or(0, |state| {
                                bytes(&state.output)
                                    + state.routes.capacity() * size_of::<(usize, f32)>()
                            })
                    }
                };
                p.ids.capacity() * size_of::<usize>() + bytes(&p.x) + scratch
            })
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

// RoPE depends only on absolute position and frequency. Build one flat
// table per Qwen tile, shared by every Q/K head in every layer. A 32-token
// tile with 64-wide heads uses 8 KiB and retains nothing between requests.
fn rotary_table(frequencies: &[f32], offset: usize, count: usize) -> Vec<(f32, f32)> {
    let mut table = Vec::with_capacity(count * frequencies.len());
    for position in offset..offset + count {
        table.extend(
            frequencies
                .iter()
                .map(|freq| (position as f32 * freq).sin_cos()),
        );
    }
    table
}

fn rotate(x: &mut [f32], factors: &[(f32, f32)]) {
    // Qwen head width is validated as a positive even number at load.
    let width = factors.len();
    for head in x.chunks_exact_mut(2 * width) {
        let (left, right) = head.split_at_mut(width);
        for ((l, r), &(s, c)) in left.iter_mut().zip(right).zip(factors) {
            (*l, *r) = (*l * c - *r * s, *l * s + *r * c);
        }
    }
}

// Only the fixed, model-derived kana marker is shared. User KV and
// interrupted tiles never enter this snapshot.
pub(crate) struct KanaMarker {
    ids: [usize; 3],
    layers: Vec<LayerCache>,
}

impl KanaMarker {
    pub(crate) fn seed(&self, prompt: &[usize]) -> Option<(Vec<usize>, Cache)> {
        // Preserve the original tile boundaries on longer prompts and
        // leave at least two tokens for the batched projection kernel.
        if !(self.ids.len() + 2..=super::PREFILL_TILE).contains(&prompt.len())
            || !prompt.starts_with(&self.ids)
        {
            return None;
        }
        Some((
            self.ids.to_vec(),
            Cache {
                len: self.ids.len(),
                layers: self.layers.clone(),
                ..Cache::default()
            },
        ))
    }
}

impl Decoder {
    pub(crate) fn kana_marker(&self, ids: Vec<usize>) -> Option<KanaMarker> {
        if !self.position.as_ref()?.resident_cpu() {
            return None;
        }
        self.marker_snapshot(ids)
    }

    // The production loader gates this on resident CPU projections above.
    // The fixture test can exercise a snapshot on Accelerate independently.
    pub(crate) fn marker_snapshot(&self, ids: Vec<usize>) -> Option<KanaMarker> {
        if self.dim != 768 || self.blocks.len() != 12 {
            return None;
        }
        let ids: [usize; 3] = ids.try_into().ok()?;
        let mut cache = Cache::default();
        self.batch(&ids, &mut cache, false, &|| false).ok()?;
        Some(KanaMarker {
            ids,
            layers: cache.layers,
        })
    }

    // Visit only projections that survived decoder validation. A tied table
    // is prepared once and then shared by the embedding and output paths.
    pub(crate) fn prepare(&mut self, cap: usize, tied: bool) -> usize {
        let mut remaining = cap;
        let mut prepare = |m: &mut Matrix| {
            if let Some(bytes) = m.expand(remaining) {
                remaining -= bytes;
            }
        };
        prepare(&mut self.output);
        for block in &mut self.blocks {
            match &mut block.qkv {
                Attention::Packed(w) => prepare(&mut w.weight),
                Attention::Separate(qkv) => {
                    for w in qkv.iter_mut() {
                        prepare(&mut w.weight)
                    }
                }
            }
            prepare(&mut block.out.weight);
            let mut expert = |e: &mut Expert| {
                prepare(&mut e.up.weight);
                if let Some(gate) = &mut e.gate {
                    prepare(&mut gate.weight);
                }
                prepare(&mut e.down.weight);
            };
            match &mut block.feed {
                FeedForward::Dense(e) => expert(e),
                FeedForward::Sparse(m) => {
                    expert(&mut m.shared);
                    for e in &mut m.experts {
                        expert(e)
                    }
                    prepare(&mut m.router);
                    prepare(&mut m.shared_gate);
                }
            }
        }
        if tied {
            self.token = self.output.clone();
        } else {
            remaining -= self.token.expand_lookup(remaining).unwrap_or(0);
        }
        if let Some(pos) = &mut self.position {
            remaining -= pos.expand_lookup(remaining).unwrap_or(0);
        }
        cap - remaining
    }

    // A changed final tile may still share an exact causal prefix with
    // the interrupted tile. Both the retained work and the new suffix
    // must use the batched CPU kernel to preserve the accumulation order.
    pub(crate) fn finish_shared_prefix(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        cancel: &dyn Fn() -> bool,
    ) -> Result<usize> {
        let Some(p) = cache.pending.as_mut() else {
            return Ok(0);
        };
        if !self.position.as_ref().is_some_and(Matrix::resident_cpu)
            || cache.len.saturating_add(ids.len()) > self.window
            || p.ids == ids
        {
            return Ok(0);
        }
        let shared = p
            .ids
            .iter()
            .zip(ids)
            .take_while(|(a, b)| a == b)
            .count()
            .min(ids.len().saturating_sub(2));
        if shared < 2 {
            return Ok(0);
        }
        if p.layer == self.blocks.len()
            || (p.layer + 1 == self.blocks.len() && !matches!(p.stage, Stage::Start))
        {
            // All layers have appended K/V. No residual or output scores
            // from the old prompt are needed to commit this prefix.
            self.discard_tail(cache, cache.len + shared);
            return Ok(shared);
        }
        // Limit partial reuse to the measured zenz CPU shape.
        if self.blocks.len() != 12 || self.dim != 768 {
            return Ok(0);
        }
        // Fully prepared blocks can reuse even two matching rows. Join
        // short prefixes in place even in the last few layers: finishing
        // them separately would add another pass through those weights.
        if shared < 6 && !self.blocks.iter().all(Block::prepared_gpt) {
            return Ok(0);
        }
        if p.layer < 9 || shared < 6 {
            // A shorter prefix amortizes the split only after more layers.
            // A second edit may arrive while its suffix is still catching up.
            if shared < 10 && p.layer.max(p.shared.feed_layers) < 4 {
                return Ok(0);
            }
            if p.shared.keys(p.layer) > 0 {
                // Another edit arrived before the suffix caught up. Only
                // the frozen rows still hold the later-layer residuals.
                p.shared.len = shared.min(p.shared.len);
            } else {
                // A new shared prefix needs at least one complete layer.
                // An existing prefix above can survive a layer-zero retry.
                if p.layer == 0 {
                    return Ok(0);
                }
                p.shared = SharedRows {
                    len: shared,
                    attention_layers: p.layer + usize::from(matches!(p.stage, Stage::Feed(_))),
                    feed_layers: p.layer,
                };
            }
            let shared = p.shared.len;
            p.x.truncate(shared);
            p.x.extend(
                ids.iter()
                    .enumerate()
                    .skip(shared)
                    .map(|(i, &id)| self.embedding(id, cache.len + i)),
            );
            p.ids = ids.to_vec();
            p.layer = 0;
            p.stage = Stage::Start;
            self.rollback(cache, cache.len);
            return Ok(0);
        }
        p.ids.truncate(shared);
        p.x.truncate(shared);
        match &mut p.stage {
            Stage::AttentionOutput(q) => q.truncate(shared),
            Stage::Feed(feed) => {
                if let Some(rows) = &mut feed.activation {
                    rows.truncate(shared);
                }
            }
            _ => {}
        }
        self.rollback(cache, cache.len);
        self.batch(&ids[..shared], cache, false, cancel)?;
        Ok(shared)
    }

    pub(crate) fn discard_tail(&self, cache: &mut Cache, n: usize) {
        cache.pending = None;
        self.rollback(cache, n);
    }

    // A cancellation can occur between layers. Each layer may then have
    // a different physical length, so trim using the known KV head width.
    pub(crate) fn rollback(&self, cache: &mut Cache, n: usize) {
        if cache.len != n {
            cache.pending = None;
        }
        for (index, layer) in cache.layers.iter_mut().enumerate() {
            let extra = cache.pending.as_ref().map_or(0, |p| {
                if index < p.layer || (index == p.layer && !matches!(p.stage, Stage::Start)) {
                    p.ids.len()
                } else {
                    p.shared.keys(index)
                }
            });
            let len = (n + extra) * (self.dim / self.groups);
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
                feed: FeedForward::new(file, &format!("blk.{i}"), n, ff, gpt)?,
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

    // Packed single-token projections may reduce in a different order.
    // Keep this shortcut on the measured, fully prepared zenz CPU shape.
    pub(crate) fn prepared_ranking(&self) -> bool {
        self.dim == 768
            && self.blocks.len() == 12
            && self.position.is_some()
            && self.output.prepared_cpu()
            && self.blocks.iter().all(Block::prepared_gpt)
    }

    // This is one linear path. Each row attends only to earlier positions
    // and itself, exactly as in successive teacher-forced decode steps.
    pub(crate) fn ranking_rows(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<Vec<f32>>> {
        let base = cache.len;
        cache.checkpoint = true;
        let states = match self.hidden(ids, cache, ids.len(), cancel) {
            Ok(states) if cancel() => {
                // Keep only hidden states and K/V before projection.
                // A retry never needs a cached batch of vocabulary rows.
                cache.len = base;
                cache.save(
                    ids,
                    self.blocks.len(),
                    Stage::Start,
                    states,
                    SharedRows::default(),
                );
                Err("cancelled".into())
            }
            result => result,
        };
        cache.checkpoint = false;
        let states = states?;
        let mut normalized = vec![Vec::new(); states.len()];
        self.norm.batch_into(&states, &mut normalized);
        let rows = self.output.batch(&normalized);
        if rows.iter().flatten().any(|v| !v.is_finite()) {
            return Err("invalid logits".into());
        }
        Ok(rows)
    }

    pub(crate) fn checked_step(
        &self,
        id: usize,
        cache: &mut Cache,
        resumable: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        cache.checkpoint = resumable;
        let result = self.step(id, cache, true, cancel);
        cache.checkpoint = false;
        if let Err(error) = &result {
            if error != "cancelled" {
                self.discard_tail(cache, cache.len);
            }
        }
        result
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

    fn embedding(&self, id: usize, position: usize) -> Vec<f32> {
        let mut x = self.token.row(id);
        if let Some(pos) = &self.position {
            add(&mut x, &pos.row(position));
        }
        x
    }

    fn hidden(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        output_rows: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<Vec<f32>>> {
        if ids.is_empty() || cache.len + ids.len() > self.window {
            return Err("invalid context length".into());
        }
        cache
            .layers
            .resize_with(self.blocks.len(), LayerCache::default);
        if cache
            .pending
            .as_ref()
            .is_some_and(|p| p.ids != ids || p.x.len() < output_rows)
        {
            // A different tile or a request for more than the retained
            // suffix must restart without any trailing K/V positions.
            cache.pending = None;
            self.rollback(cache, cache.len);
        }
        let (start, mut stage, mut x, shared) = if let Some(p) = cache.pending.take() {
            (p.layer, p.stage, p.x, p.shared)
        } else {
            let x: Vec<_> = ids
                .iter()
                .enumerate()
                .map(|(i, &id)| {
                    #[cfg(all(test, feature = "probes"))]
                    let i = cache.branch_depths.get(i).copied().unwrap_or(i);
                    self.embedding(id, cache.len + i)
                })
                .collect();
            (0, Stage::Start, x, SharedRows::default())
        };
        // Each projection consumes its normalized inputs synchronously. Reuse
        // the same rows for both norms in every layer, local to this call.
        let mut norm: Vec<_> = (0..ids.len())
            .map(|_| Vec::with_capacity(self.dim))
            .collect();
        let rotations = if self.position.is_none() {
            rotary_table(&self.frequencies, cache.len, ids.len())
        } else {
            Vec::new()
        };
        for index in start..self.blocks.len() {
            let block = &self.blocks[index];
            // An intermediate prompt tile contributes only K/V to later
            // tokens. No subsequent layer reads its final residual.
            let last = index + 1 == self.blocks.len();
            let kv_only = last && output_rows == 0;
            if kv_only && matches!(stage, Stage::Feed(_)) {
                // Appending to an interrupted final tile makes the saved
                // feed-forward work unnecessary. Its K/V is already present.
                x.clear();
                break;
            }
            let skip_attention = shared.keys(index);
            let mut progress = if let Stage::Feed(saved) = stage {
                saved
            } else {
                let q = if let Stage::AttentionOutput(q) = stage {
                    q
                } else {
                    if cancel() {
                        cache.save(ids, index, Stage::Start, x, shared);
                        return Err("cancelled".into());
                    }
                    let layer = &mut cache.layers[index];
                    let norm = &mut norm[skip_attention..];
                    block.pre.batch_into(&x[skip_attention..], norm);
                    // Process positions in order. Only previous and current keys are
                    // visible to a query, just as in the one-token decoding path.
                    match &block.qkv {
                        Attention::Packed(w) => {
                            let mut packed = w.batch(norm);
                            #[cfg(all(test, feature = "probes"))]
                            let mut depths = cache.branch_depths.iter();
                            for y in &mut packed {
                                #[cfg(all(test, feature = "probes"))]
                                if let Some(&depth) = depths.next() {
                                    let width = (cache.len + depth) * self.dim;
                                    layer.k.truncate(width);
                                    layer.v.truncate(width);
                                }
                                layer.k.extend_from_slice(&y[self.dim..2 * self.dim]);
                                layer.v.extend_from_slice(&y[2 * self.dim..]);
                                if !kv_only {
                                    y.truncate(self.dim);
                                    self.attention(y, layer, &mut cache.scores);
                                }
                            }
                            packed
                        }
                        Attention::Separate(weights) => {
                            let parallel = weights.iter().all(|w| w.weight.resident_cpu())
                                && rayon::current_num_threads() > 1;
                            let (mut queries, (keys, values)) = together(
                                parallel,
                                || {
                                    if kv_only {
                                        Vec::new()
                                    } else {
                                        weights[0].batch(norm)
                                    }
                                },
                                || {
                                    together(
                                        parallel,
                                        || weights[1].batch(norm),
                                        || weights[2].batch(norm),
                                    )
                                },
                            );
                            for (i, (mut k, v)) in keys.into_iter().zip(values).enumerate() {
                                let width = self.frequencies.len();
                                let factors = &rotations[i * width..(i + 1) * width];
                                rotate(&mut k, factors);
                                layer.k.extend(k);
                                layer.v.extend(v);
                                if let Some(q) = queries.get_mut(i) {
                                    rotate(q, factors);
                                    self.attention(q, layer, &mut cache.scores);
                                }
                            }
                            queries
                        }
                    }
                };
                if kv_only {
                    x.clear();
                    break;
                }
                if cancel() {
                    cache.save(ids, index, Stage::AttentionOutput(q), x, shared);
                    return Err("cancelled".into());
                }
                // Earlier residuals no longer feed a later layer. Keep all
                // K/V above, but project only the required suffix here.
                let skip = if last {
                    q.len().saturating_sub(output_rows)
                } else {
                    0
                };
                if skip > 0 {
                    x.drain(..skip);
                }
                for (v, out) in x[skip_attention..]
                    .iter_mut()
                    .zip(block.out.batch(&q[skip..]))
                {
                    add(v, &out);
                }
                FeedProgress::default()
            };
            // A resumed feed stage may already hold only the suffix.
            let skip_feed = if index < shared.feed_layers {
                shared.len
            } else {
                0
            };
            let post = &mut norm[skip_feed..x.len()];
            // Sparse routing may still need later tokens after the saved
            // projection. Dense down needs only its activation.
            if progress.activation.is_none() || matches!(&block.feed, FeedForward::Sparse(_)) {
                block.post.batch_into(&x[skip_feed..], post);
            }
            let output = match block.feed.run(post, cancel, &mut progress) {
                Ok(output) => output,
                Err(error) => {
                    cache.save(ids, index, Stage::Feed(progress), x, shared);
                    return Err(error);
                }
            };
            stage = Stage::Start;
            for (v, out) in x[skip_feed..].iter_mut().zip(output) {
                add(v, &out);
            }
        }
        cache.len += ids.len();
        Ok(x)
    }

    // Exercise candidate optimizations without enabling them on Apple.
    // The backend parity child also counts every hardware dispatch.
    #[cfg(all(test, feature = "probes"))]
    pub(crate) fn check_zenz_resumption(&self, key: &str, ids: &[usize], backend: &str) {
        use crate::backend_parity::argmax;
        use std::cell::Cell;
        assert_eq!(ids.len(), 10);
        assert_eq!(self.blocks.len(), 12);
        let checkpoint = || Cache {
            checkpoint: true,
            ..Cache::default()
        };
        let stop_at = |at| {
            let calls = Cell::new(0);
            move || {
                calls.set(calls.get() + 1);
                calls.get() == at
            }
        };
        let project = |states: Vec<Vec<f32>>| {
            self.project(states.last().unwrap(), &mut Vec::new(), &|| false)
                .unwrap()
        };
        let collect = |mut cache: Cache, first: Vec<f32>| {
            assert_eq!(cache.len, ids.len());
            let next = self
                .step(argmax(&first), &mut cache, true, &|| false)
                .unwrap();
            let kv: Vec<_> = cache
                .layers
                .iter()
                .flat_map(|layer| layer.k.iter().chain(&layer.v))
                .copied()
                .collect();
            assert_eq!(kv.len(), 2 * 12 * 11 * 768);
            [first, next, kv]
        };
        let mut full = checkpoint();
        let first = project(self.hidden(ids, &mut full, ids.len(), &|| false).unwrap());
        let expected = collect(full, first);
        let check = |case: &str, actual: [Vec<f32>; 3]| {
            for (i, (a, b)) in expected.iter().zip(&actual).enumerate() {
                assert_eq!(a.len(), b.len());
                if i < 2 {
                    assert_eq!(argmax(a), argmax(b), "{key} {backend} {case} row {i}");
                }
                let mut peak = 0.0f32;
                let mut total = 0.0f64;
                let mut different = 0;
                for (&x, &y) in a.iter().zip(b) {
                    let d = (x - y).abs();
                    assert!(d.is_finite());
                    peak = peak.max(d);
                    total += f64::from(d).powi(2);
                    different += usize::from(x.to_bits() != y.to_bits());
                }
                let rms = (total / a.len() as f64).sqrt();
                eprintln!("{key} {backend} {case} row={i} different={different}/{} peak={peak:.7} rms={rms:.7}",a.len());
                assert!(peak < 0.02 && rms < 0.002);
                if backend == "cpu" {
                    assert_eq!(different, 0);
                }
            }
        };

        // Interrupt after the last up projection has produced three rows.
        let mut suffix = checkpoint();
        let interrupted = self.hidden(ids, &mut suffix, 3, &stop_at(48));
        assert_eq!(interrupted.unwrap_err(), "cancelled");
        assert_eq!(suffix.pending.as_ref().unwrap().x.len(), 3);
        let states = self.hidden(ids, &mut suffix, 3, &|| false).unwrap();
        assert_eq!(states.len(), 3);
        check("suffix", collect(suffix, project(states)));

        // Stop after appending all K/V for a different prompt. Keep only
        // the six matching positions, then interrupt again after the head.
        let mut edit = checkpoint();
        let mut previous = ids.to_vec();
        previous[6] = (ids[6] + 1) % expected[0].len();
        let interrupted = self.batch(&previous, &mut edit, true, &stop_at(46));
        assert_eq!(interrupted.unwrap_err(), "cancelled");
        self.discard_tail(&mut edit, 6);
        let interrupted = self.batch(&ids[6..], &mut edit, true, &stop_at(50));
        assert_eq!(interrupted.unwrap_err(), "cancelled");
        let first = self.batch(&ids[6..], &mut edit, true, &|| false).unwrap();
        check("edited", collect(edit, first));
    }

    #[cfg(test)]
    pub(crate) fn verify(&self, ids: &[usize], cache: &mut Cache) -> Result<Vec<usize>> {
        let states = self.hidden(ids, cache, ids.len(), &|| false)?;
        let normalized: Vec<_> = states.iter().map(|v| self.norm.run(v)).collect();
        self.output
            .batch(&normalized)
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .map(|(id, _)| id)
                    .ok_or("missing distribution".into())
            })
            .collect()
    }

    fn output_rows(&self, tokens: usize) -> usize {
        if self.position.as_ref().is_some_and(Matrix::resident_cpu) {
            // A singleton packed projection changes the reduction order.
            // Only the final output projection and dense feed-forward
            // consume these rows. Their weights must all be expanded.
            if tokens > 1 && self.blocks.last().is_some_and(Block::prepared_tail) {
                return 1;
            }
            tokens.min(3)
        } else {
            tokens
        }
    }

    pub(crate) fn batch(
        &self,
        ids: &[usize],
        cache: &mut Cache,
        logits: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        // A completed vocabulary tile is meaningful only for the exact
        // pending hidden state. hidden() invalidates all other pending IDs.
        let mut scores = match cache.pending.as_mut() {
            Some(Pending {
                ids: saved,
                stage: Stage::Projection(scores),
                ..
            }) if saved == ids => std::mem::take(scores),
            _ => Vec::new(),
        };
        let rows = if logits {
            self.output_rows(ids.len())
        } else {
            0
        };
        let x = self.hidden(ids, cache, rows, cancel)?;
        if !logits {
            return Ok(Vec::new());
        }
        let result = self.project(x.last().unwrap(), &mut scores, cancel);
        if cache.checkpoint && result.is_err() {
            cache.len -= ids.len();
            cache.save(
                ids,
                self.blocks.len(),
                Stage::Projection(scores),
                x,
                SharedRows::default(),
            );
        }
        result
    }

    fn project(
        &self,
        last: &[f32],
        scores: &mut Vec<f32>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        if cancel() {
            return Err("cancelled".into());
        }
        self.output.logits(&self.norm.run(last), scores, cancel)?;
        if cancel() {
            return Err("cancelled".into());
        }
        if scores.iter().any(|v| !v.is_finite()) {
            return Err("invalid logits".into());
        }
        Ok(std::mem::take(scores))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "probes")]
    fn uninterrupted_and_resumed_ranking_rows_match_serial_steps() {
        let model = crate::Model::from_bytes(crate::test_gguf::fixture(false)).unwrap();
        let mut decoder = model.decoder;
        decoder.prepare(1 << 20, false);
        if !decoder.output.prepared_cpu() {
            return;
        }
        let ids = [3, 9, 8, 7, 5, 3, 2, 1];
        let prompt = || {
            let mut cache = Cache::default();
            decoder
                .batch(&[1, 2], &mut cache, false, &|| false)
                .unwrap();
            cache
        };
        let mut serial = prompt();
        let expected = ids.map(|id| decoder.step(id, &mut serial, true, &|| false).unwrap());
        for stop in 0..=5 {
            let mut cache = prompt();
            if stop > 0 {
                let polls = std::cell::Cell::new(0);
                let result = decoder.ranking_rows(&ids, &mut cache, &|| {
                    polls.set(polls.get() + 1);
                    polls.get() == stop
                });
                assert_eq!(result.unwrap_err(), "cancelled");
                assert_eq!(cache.len, 2);
                assert!(!cache.checkpoint);
                decoder.rollback(&mut cache, 2);
            }
            let rows = decoder.ranking_rows(&ids, &mut cache, &|| false).unwrap();
            assert_eq!(rows, expected);
            assert_eq!(cache.len, serial.len);
            assert_eq!(cache.layers[0].k, serial.layers[0].k);
            assert_eq!(cache.layers[0].v, serial.layers[0].v);
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    fn last_layer_suffix_survives_every_checkpoint() {
        // Construct the decoder without the environment's load-time budget.
        let mut file = File::parse(crate::probes::tiny_gguf(false).into()).unwrap();
        let mut decoder = Decoder::new(&mut file, 256).unwrap();
        check_last_layer(&decoder);
        if !decoder.position.as_ref().unwrap().resident_cpu() {
            return;
        }
        let block = decoder.blocks.last_mut().unwrap();
        let FeedForward::Dense(expert) = &mut block.feed else {
            unreachable!()
        };
        for weight in [&mut block.out.weight, &mut expert.up.weight] {
            weight.expand(usize::MAX).unwrap();
        }
        assert_eq!(decoder.output_rows(7), 3);
        check_last_layer(&decoder);
        let FeedForward::Dense(expert) = &mut decoder.blocks.last_mut().unwrap().feed else {
            unreachable!()
        };
        expert.down.weight.expand(usize::MAX).unwrap();
        assert_eq!(decoder.output_rows(7), 1);
        check_last_layer(&decoder);
    }

    #[cfg(feature = "probes")]
    fn check_last_layer(decoder: &Decoder) {
        let ids = [1, 2, 3, 4, 5, 6, 7];
        let mut full = Cache::default();
        let states = decoder
            .hidden(&ids, &mut full, ids.len(), &|| false)
            .unwrap();
        assert_eq!(states.len(), ids.len());
        let expected = decoder
            .project(states.last().unwrap(), &mut Vec::new(), &|| false)
            .unwrap();
        // The one-layer fixture polls at QKV, attention output, FFN up,
        // FFN down and both sides of the vocabulary projection.
        let interrupted = |stop| {
            let mut cache = Cache {
                checkpoint: true,
                ..Cache::default()
            };
            let n = std::cell::Cell::new(0usize);
            let result = decoder.batch(&ids, &mut cache, true, &|| {
                n.set(n.get() + 1);
                n.get() == stop
            });
            assert_eq!(result.unwrap_err(), "cancelled");
            if stop >= 3 && decoder.position.as_ref().unwrap().resident_cpu() {
                assert_eq!(
                    cache.pending.as_ref().unwrap().x.len(),
                    decoder.output_rows(ids.len())
                );
            }
            cache
        };
        for stop in 1..=6 {
            let mut cache = interrupted(stop);
            let scores = decoder.batch(&ids, &mut cache, true, &|| false).unwrap();
            assert_eq!(scores, expected);
            assert_eq!(cache.len, ids.len());
            assert_eq!(cache.layers[0].k, full.layers[0].k);
            assert_eq!(cache.layers[0].v, full.layers[0].v);
            // A verifier needs all positions, even after a suffix checkpoint.
            let mut cache = interrupted(stop);
            assert_eq!(
                decoder
                    .hidden(&ids, &mut cache, ids.len(), &|| false)
                    .unwrap(),
                states
            );
            if stop > 1 {
                // Extending the prompt can turn this tile into K/V only.
                let mut cache = interrupted(stop);
                assert!(decoder
                    .batch(&ids, &mut cache, false, &|| true)
                    .unwrap()
                    .is_empty());
                assert_eq!(cache.len, ids.len());
                assert_eq!(cache.layers[0].k, full.layers[0].k);
                assert_eq!(cache.layers[0].v, full.layers[0].v);
            }
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    fn edited_tile_commits_only_identical_batched_keys() {
        let model = crate::Model::from_bytes(crate::probes::tiny_gguf(false)).unwrap();
        let decoder = &model.decoder;
        if !decoder.position.as_ref().unwrap().resident_cpu() {
            return;
        }
        let original = [1, 2, 3, 4, 5, 6, 7];
        let scope = model.scoped("doc", "kana");
        for stop in 2..=6 {
            for (changed, expected) in [
                (&[1, 2, 3, 4, 8, 9][..], 4),
                (&[1, 2, 3, 4, 5, 6, 8], 5),
                (&[1, 2, 3, 4, 5], 3),
                (&[1, 8, 9, 10], 0),
            ] {
                scope.clear();
                let checks = std::cell::Cell::new(0);
                let interrupted = scope.acquire(original.to_vec(), &|| {
                    checks.set(checks.get() + 1);
                    checks.get() == stop
                });
                assert!(matches!(interrupted, Err(e) if e == "cancelled"));
                // Another cancellation at the start of the changed suffix
                // must keep the verified positions, with no stale logits.
                assert!(
                    matches!(scope.acquire(changed.to_vec(), &||true), Err(e) if e=="cancelled")
                );
                {
                    let slot = model.slot.lock().unwrap();
                    let entry = slot.entry.as_ref().unwrap();
                    assert_eq!(entry.ids, changed[..expected]);
                    assert_eq!(entry.cache.len, expected);
                    assert!(entry.logits.is_empty());
                }
                let mut reference = Cache::default();
                let scores = decoder
                    .batch(changed, &mut reference, true, &|| false)
                    .unwrap();
                let resumed = scope.acquire(changed.to_vec(), &|| false).unwrap();
                let actual = resumed.entry.as_ref().unwrap();
                assert_eq!(actual.logits, scores);
                assert_eq!(actual.cache.layers[0].k, reference.layers[0].k);
                assert_eq!(actual.cache.layers[0].v, reference.layers[0].v);
            }
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    #[ignore = "manual interrupted edit comparison on zenz fixtures"]
    fn interrupted_zenz_edits_match_fresh_tiles() {
        if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
            return;
        }
        for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
            let model = crate::Model::load(std::env::var_os(key).unwrap()).unwrap();
            if !model.decoder.position.as_ref().unwrap().resident_cpu() {
                continue;
            }
            let scope = model.scoped("edit", "kana");
            let encode = |reading| {
                model
                    .tokenizer
                    .encode(&model.kana_prompt.build("", reading).unwrap())
            };
            let old = encode("きょうはいいてんきで");
            let new = encode("きょうはいいてんきです");
            let shared = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let (scores, layers) = {
                let lease = scope.acquire(new.clone(), &|| false).unwrap();
                let entry = lease.entry.as_ref().unwrap();
                (entry.logits.clone(), entry.cache.layers.clone())
            };
            let bits = |xs: &[f32]| xs.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
            // Four boundaries after one, two, three, six and nine layers,
            // plus every checkpoint after the final K/V write.
            for stop in [
                5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 25, 26, 27, 28, 37, 38, 39, 40, 46, 47,
                48, 49, 50,
            ] {
                scope.clear();
                let checks = std::cell::Cell::new(0);
                let cancelled = scope.acquire(old.clone(), &|| {
                    checks.set(checks.get() + 1);
                    checks.get() == stop
                });
                assert!(matches!(cancelled, Err(e) if e=="cancelled"));
                let retry = scope.acquire(new.clone(), &|| true);
                assert!(matches!(retry,Err(e) if e=="cancelled"));
                {
                    let slot = model.slot.lock().unwrap();
                    let entry = slot.entry.as_ref().unwrap();
                    if stop < 37 {
                        let p = entry.cache.pending.as_ref().unwrap();
                        assert_eq!(p.ids, new[entry.ids.len()..]);
                        assert_eq!(p.shared.len, shared - entry.ids.len());
                    } else if stop >= 46 {
                        assert_eq!(entry.ids, new[..shared]);
                    } else {
                        let p = entry.cache.pending.as_ref().unwrap();
                        assert_eq!(p.ids, new[entry.ids.len()..shared]);
                    }
                }
                if stop < 37 {
                    // Cross the join with multiple cancellations during
                    // suffix-only attention, activation and down stages.
                    for budget in [1, 1, 1, 1, 5, 5, 9, 3] {
                        let calls = std::cell::Cell::new(0);
                        let interrupted = scope.acquire(new.clone(), &|| {
                            calls.set(calls.get() + 1);
                            calls.get() > budget
                        });
                        assert!(matches!(interrupted,Err(e) if e=="cancelled"));
                    }
                }
                let lease = scope.acquire(new.clone(), &|| false).unwrap();
                let entry = lease.entry.as_ref().unwrap();
                assert_eq!(bits(&entry.logits), bits(&scores));
                assert_eq!(entry.cache.len, new.len());
                for (a, b) in entry.cache.layers.iter().zip(&layers) {
                    assert_eq!(bits(&a.k), bits(&b.k));
                    assert_eq!(bits(&a.v), bits(&b.v));
                }
            }
            // The second edit can extend or shorten the common prefix.
            // Neither the unverified suffix nor stale earlier rows may leak.
            let mut longer = new.clone();
            longer[shared + 2] = (longer[shared + 2] + 1) % scores.len();
            let mut shorter = new.clone();
            shorter[shared] = old[shared];
            let mut both = longer.clone();
            both[shared] = old[shared];
            // Also check shorter prefixes after any fixed marker, then
            // edit again while the suffix is catching up at layer zero.
            let fixed = model
                .marker
                .as_ref()
                .and_then(|m| m.seed(&new))
                .map_or(0, |(ids, _)| ids.len());
            let mut two = new.clone();
            two[fixed + 2] = (two[fixed + 2] + 1) % scores.len();
            let mut three = new.clone();
            three[fixed + 3] = (three[fixed + 3] + 1) % scores.len();
            let mut six = new.clone();
            six[fixed + 6] = (six[fixed + 6] + 1) % scores.len();
            let mut seven = new.clone();
            seven[fixed + 7] = (seven[fixed + 7] + 1) % scores.len();
            let prepared = model.decoder.blocks.iter().all(Block::prepared_gpt);
            if crate::Model::prepare_budget() >= 384 << 20 {
                assert!(prepared);
            }
            let long = shared - fixed;
            for (first, second, initial, middle, expected) in [
                (5, 2, &old, &longer, long),
                (6, 3, &both, &shorter, long),
                (9, 6, &old, &longer, long),
                (10, 7, &both, &shorter, long),
                (13, 2, &old, &longer, long),
                (14, 3, &both, &shorter, long),
                (15, 14, &old, &longer, long),
                (16, 15, &both, &shorter, long),
                (17, 3, &six, &seven, 6),
                (19, 3, &six, &seven, 6),
                (33, 3, &six, &seven, 6),
                (35, 3, &six, &seven, 6),
                (18, 3, &three, &seven, 3),
                (36, 3, &three, &seven, 3),
                (17, 3, &two, &seven, 2),
                (37, 3, &two, &seven, 2),
                (39, 3, &three, &seven, 3),
                (42, 3, &two, &seven, 2),
                (44, 3, &three, &seven, 3),
                (45, 3, &two, &seven, 2),
            ] {
                if expected < 6 && !prepared {
                    continue;
                }
                scope.clear();
                for (prompt, stop) in [(initial, first), (middle, second), (&new, 1)] {
                    let calls = std::cell::Cell::new(0);
                    let result = scope.acquire(prompt.clone(), &|| {
                        calls.set(calls.get() + 1);
                        calls.get() == stop
                    });
                    assert!(matches!(result, Err(e) if e=="cancelled"));
                }
                {
                    let slot = model.slot.lock().unwrap();
                    let entry = slot.entry.as_ref().unwrap();
                    let p = entry.cache.pending.as_ref().unwrap();
                    assert_eq!(p.shared.len, expected);
                    assert_eq!(p.shared.feed_layers, (first - 1) / 4);
                }
                let lease = scope.acquire(new.clone(), &|| false).unwrap();
                let entry = lease.entry.as_ref().unwrap();
                assert_eq!(bits(&entry.logits), bits(&scores));
                for (a, b) in entry.cache.layers.iter().zip(&layers) {
                    assert_eq!(bits(&a.k), bits(&b.k));
                    assert_eq!(bits(&a.v), bits(&b.v));
                }
            }
            println!(
                "{key} shared={shared} exact_logits={} layers={}",
                scores.len(),
                layers.len()
            );
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    fn rollback_keeps_matching_rows_only_until_their_attention_boundary() {
        let model = crate::Model::from_bytes(crate::probes::tiny_gguf(false)).unwrap();
        let decoder = &model.decoder;
        let width = decoder.dim / decoder.groups;
        let mut cache = Cache {
            len: 1,
            checkpoint: true,
            layers: vec![
                LayerCache {
                    k: vec![0.; 7 * width],
                    v: vec![0.; 7 * width]
                };
                5
            ],
            ..Cache::default()
        };
        // The suffix finished one layer. Its prefix already completed
        // three layers and the attention part of layer four.
        cache.save(
            &[1, 2, 3, 4, 5, 6],
            1,
            Stage::Start,
            vec![vec![0.; width]; 6],
            SharedRows {
                len: 3,
                attention_layers: 4,
                feed_layers: 3,
            },
        );
        decoder.rollback(&mut cache, 1);
        for (layer, n) in cache.layers.iter().zip([7, 4, 4, 4, 1]) {
            assert_eq!((layer.k.len(), layer.v.len()), (n * width, n * width));
        }
        decoder.discard_tail(&mut cache, 1);
        assert!(!cache.interrupted());
        assert!(cache
            .layers
            .iter()
            .all(|l| l.k.len() == width && l.v.len() == width));
    }

    #[test]
    fn marker_requires_an_exact_prefix_and_a_batched_tail() {
        let marker = KanaMarker {
            ids: [1, 2, 3],
            layers: vec![LayerCache {
                k: vec![1., 2., 3.],
                v: vec![4., 5., 6.],
            }],
        };
        assert!(marker.seed(&[1, 2, 0, 4, 5]).is_none());
        assert!(marker.seed(&[1, 2, 3, 4]).is_none());
        let mut prompt = vec![1, 2, 3, 4, 5];
        let (ids, mut first) = marker.seed(&prompt).unwrap();
        assert_eq!(ids, [1, 2, 3]);
        first.rewind(0);
        prompt.resize(crate::PREFILL_TILE, 6);
        let (_, second) = marker.seed(&prompt).unwrap();
        assert_eq!(second.len, 3);
        assert_eq!(second.layers[0].k, [1., 2., 3.]);
        assert_eq!(second.layers[0].v, [4., 5., 6.]);
        prompt.push(7);
        assert!(marker.seed(&prompt).is_none());
    }

    #[cfg(feature = "probes")]
    #[test]
    #[ignore = "manual intermediate tile comparison on all three fixtures"]
    fn intermediate_tile_matches_full_hidden() {
        use crate::backend_parity::{fixture, FIXTURES};
        if std::env::var_os("TSUGU_TILE_PROBE").is_none() {
            return;
        }
        for key in FIXTURES {
            let (model, ids) = fixture(key);
            let decoder = &model.decoder;
            let mut full = Cache::default();
            let mut intermediate = Cache::default();
            let states = decoder
                .hidden(&ids, &mut full, ids.len(), &|| false)
                .unwrap();
            // Shortening a prompt can make the same interrupted intermediate
            // tile responsible for the final distribution.
            let mut trimmed = Cache {
                checkpoint: true,
                ..Cache::default()
            };
            let checks = std::cell::Cell::new(0);
            let interrupted = decoder.batch(&ids, &mut trimmed, false, &|| {
                checks.set(checks.get() + 1);
                checks.get() == 2
            });
            assert_eq!(interrupted.unwrap_err(), "cancelled");
            assert!(trimmed.interrupted());
            let scores = decoder.batch(&ids, &mut trimmed, true, &|| false).unwrap();
            let reference = decoder
                .project(states.last().unwrap(), &mut Vec::new(), &|| false)
                .unwrap();
            assert!(decoder
                .batch(&ids, &mut intermediate, false, &|| false)
                .unwrap()
                .is_empty());
            assert_eq!(full.len, intermediate.len);
            assert_eq!(full.layers.len(), intermediate.layers.len());
            let same = |a: &[f32], b: &[f32]| {
                a.iter()
                    .map(|v| v.to_bits())
                    .eq(b.iter().map(|v| v.to_bits()))
            };
            assert!(same(&reference, &scores));
            assert_eq!(full.len, trimmed.len);
            assert_eq!(full.layers.len(), trimmed.layers.len());
            for (a, b) in full.layers.iter().zip(&trimmed.layers) {
                assert!(same(&a.k, &b.k) && same(&a.v, &b.v));
            }
            for (a, b) in full.layers.iter().zip(&intermediate.layers) {
                assert!(same(&a.k, &b.k) && same(&a.v, &b.v));
            }
            let tail = &ids[..4];
            let expected = decoder.batch(tail, &mut full, true, &|| false).unwrap();
            let actual = decoder
                .batch(tail, &mut intermediate, true, &|| false)
                .unwrap();
            assert!(same(&expected, &actual));
            println!(
                "{key} intermediate={} layers={} next_logits={} prepared_bytes={}",
                ids.len(),
                full.layers.len(),
                actual.len(),
                model.prepared_bytes()
            );
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    #[ignore = "manual split of decoder and vocabulary projection time"]
    fn cpu_projection_share() {
        use crate::backend_parity::{argmax, fixture, FIXTURES};
        use std::time::Instant;
        if std::env::var_os("TSUGU_CPU_PROBE").is_none() {
            return;
        }
        for key in FIXTURES {
            let (model, prompt) = fixture(key);
            let mut samples = [[[0u128; 7]; 3]; 2];
            let mut reference = [None; 2];
            for trial in 0..=7 {
                let mut cache = Cache::default();
                let mut token = [0];
                for (step, [layers, head, share]) in samples.iter_mut().enumerate() {
                    let ids = if step == 0 { prompt.as_slice() } else { &token };
                    let start = Instant::now();
                    let states = model
                        .decoder
                        .hidden(
                            ids,
                            &mut cache,
                            model.decoder.output_rows(ids.len()),
                            &|| false,
                        )
                        .unwrap();
                    let hidden = start.elapsed().as_nanos();
                    let start = Instant::now();
                    let scores = model
                        .decoder
                        .project(states.last().unwrap(), &mut Vec::new(), &|| false)
                        .unwrap();
                    let project = start.elapsed().as_nanos();
                    token[0] = argmax(&scores);
                    assert_eq!(*reference[step].get_or_insert(token[0]), token[0]);
                    if trial > 0 {
                        layers[trial - 1] = hidden;
                        head[trial - 1] = project;
                        share[trial - 1] = project * 1000 / (hidden + project).max(1);
                    }
                }
            }
            for (step, times) in samples.into_iter().enumerate() {
                let [hidden, project, share] = times.map(|mut values| {
                    values.sort_unstable();
                    values[3]
                });
                println!(
                    "{key} workers={} prompt={} prepared_bytes={} step={step} median hidden_us={} project_us={} project_per_mille={share}",
                    rayon::current_num_threads(), prompt.len(), model.prepared_bytes(), hidden / 1000, project / 1000
                );
            }
        }
    }

    fn rotate_original(x: &mut [f32], frequencies: &[f32], offset: usize) {
        for head in x.chunks_exact_mut(frequencies.len() * 2) {
            let (left, right) = head.split_at_mut(frequencies.len());
            for ((l, r), freq) in left.iter_mut().zip(right).zip(frequencies) {
                let (s, c) = (offset as f32 * freq).sin_cos();
                (*l, *r) = (*l * c - *r * s, *l * s + *r * c);
            }
        }
    }

    #[test]
    fn shared_rope_matches_per_head_at_absolute_positions() {
        for head in [2, 4, 64, 128] {
            let frequencies: Vec<_> = (0..head / 2)
                .map(|i| 1_000_000.0f32.powf(-2.0 * i as f32 / head as f32))
                .collect();
            for (offset, count) in [(0, 32), (31, 2), (257, 17), (8191, 1)] {
                let table = rotary_table(&frequencies, offset, count);
                assert_eq!(table.len(), count * head / 2);
                for (i, row) in table.chunks_exact(head / 2).enumerate() {
                    for heads in [1, 2, 14] {
                        let mut actual: Vec<_> = (0..heads * head)
                            .map(|j| ((i + j * 7) % 103) as f32 / 13.0 - 4.0)
                            .collect();
                        let mut expected = actual.clone();
                        rotate_original(&mut expected, &frequencies, offset + i);
                        rotate(&mut actual, row);
                        assert!(actual
                            .iter()
                            .zip(expected)
                            .all(|(x, y)| x.to_bits() == y.to_bits()));
                    }
                }
            }
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    #[ignore = "serial Qwen RoPE comparison, run optimized"]
    fn benchmark_shared_rope() {
        use std::{hint::black_box, time::Instant};
        let frequencies: Vec<_> = (0..32)
            .map(|i| 1_000_000.0f32.powf(-2.0 * i as f32 / 64.0))
            .collect();
        for count in [1, 24, 32] {
            let mut samples = [Vec::new(), Vec::new()];
            for trial in 0..31 {
                for arm in [trial % 2, 1 - trial % 2] {
                    let mut q = vec![0.125; 14 * 64];
                    let mut k = vec![0.625; 2 * 64];
                    let start = Instant::now();
                    let table = (arm == 1).then(|| rotary_table(black_box(&frequencies), 9, count));
                    for _ in 0..24 {
                        for i in 0..count {
                            for x in [&mut q, &mut k] {
                                if let Some(table) = &table {
                                    rotate(black_box(x), &table[i * 32..(i + 1) * 32]);
                                } else {
                                    rotate_original(black_box(x), black_box(&frequencies), 9 + i);
                                }
                            }
                        }
                    }
                    samples[arm].push(start.elapsed().as_nanos());
                }
            }
            let [old, new] = samples.map(|mut times| {
                times.sort_unstable();
                times[15]
            });
            println!("Qwen RoPE tokens={count} median_ns={old} -> {new}");
        }
    }

    fn allocating_norm(norm: &Norm, x: &[Vec<f32>]) -> Vec<Vec<f32>> {
        x.iter()
            .map(|row| {
                let n = row.len() as f32;
                let mean = if norm.bias.is_some() {
                    row.iter().sum::<f32>() / n
                } else {
                    0.0
                };
                let variance = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
                let scale = (variance + norm.epsilon).sqrt().recip();
                let mut y: Vec<_> = row
                    .iter()
                    .zip(&norm.weight)
                    .map(|(v, w)| (v - mean) * scale * w)
                    .collect();
                if let Some(bias) = &norm.bias {
                    add(&mut y, bias);
                }
                y
            })
            .collect()
    }

    fn norm_fixture(rows: usize, dim: usize, biased: bool) -> (Norm, Vec<Vec<f32>>) {
        let norm = Norm {
            weight: (0..dim).map(|i| (i % 13) as f32 / 9.0).collect(),
            bias: biased.then(|| vec![0.125; dim]),
            epsilon: 1e-5,
        };
        let x = (0..rows)
            .map(|i| (0..dim).map(|j| ((i + 1) * j % 37) as f32 - 18.0).collect())
            .collect();
        (norm, x)
    }

    #[test]
    fn norm_scratch_preserves_values_and_storage() {
        for (rows, dim) in [(1, 7), (12, 768), (32, 896)] {
            let mut scratch = vec![vec![f32::NAN; dim]; rows];
            let pointers: Vec<_> = scratch.iter().map(Vec::as_ptr).collect();
            for biased in [false, true, false] {
                let (norm, mut x) = norm_fixture(rows, dim, biased);
                if biased {
                    x[0].fill(1.0);
                }
                norm.batch_into(&x, &mut scratch);
                assert_eq!(scratch, allocating_norm(&norm, &x));
                assert!(scratch.iter().map(Vec::as_ptr).eq(pointers.iter().copied()));
            }
        }
    }

    #[cfg(feature = "probes")]
    #[test]
    #[ignore = "serial normalization A/B, run optimized"]
    fn benchmark_norm_scratch() {
        use std::{hint::black_box, time::Instant};
        for (depth, rows, dim, biased) in [
            (12, 12, 768, true),
            (24, 32, 896, false),
            (24, 1, 896, false),
        ] {
            let (norm, x) = norm_fixture(rows, dim, biased);
            let mut samples = [Vec::new(), Vec::new()];
            for i in 0..31 {
                for idx in [i % 2, 1 - i % 2] {
                    let start = Instant::now();
                    if idx == 0 {
                        for _ in 0..2 * depth {
                            black_box(allocating_norm(&norm, black_box(&x)));
                        }
                    } else {
                        let mut scratch: Vec<_> =
                            (0..rows).map(|_| Vec::with_capacity(dim)).collect();
                        for _ in 0..2 * depth {
                            norm.batch_into(black_box(&x), &mut scratch);
                            black_box(&scratch);
                        }
                    }
                    samples[idx].push(start.elapsed().as_nanos());
                }
            }
            let [old, new] = samples.map(|mut v| {
                v.sort_unstable();
                v[15]
            });
            println!("depth={depth} rows={rows} dim={dim} median_ns={old} -> {new}");
        }
    }

    #[test]
    fn sparse_checkpoint_counts_retained_capacity_after_route_consumption() {
        let mut cache = Cache {
            checkpoint: true,
            ..Cache::default()
        };
        let mut routes = vec![(0, 0.75), (1, 0.25)];
        routes.pop();
        let progress = FeedProgress {
            activation: Some(vec![vec![0.; 8]]),
            sparse: Some(SparseProgress {
                output: vec![vec![0.; 4]],
                token: 0,
                routes,
            }),
        };
        cache.save(
            &[7],
            0,
            Stage::Feed(progress),
            vec![vec![0.; 4]],
            SharedRows::default(),
        );
        assert_eq!(
            cache.allocated(),
            size_of::<usize>()
                + 3 * size_of::<Vec<f32>>()
                + (4 + 8 + 4) * size_of::<f32>()
                + 2 * size_of::<(usize, f32)>()
        );
    }

    #[test]
    fn sparse_top_k_retains_probability_mass_unless_normalized() {
        let logits = [0.0, 3.0f32.ln(), 2.0f32.ln()];
        let raw = select_experts(&logits, 2, false);
        let scaled = select_experts(&logits, 2, true);
        assert_eq!([raw[0].0, raw[1].0], [1, 2]);
        assert!((raw[0].1 - 0.5).abs() < 1e-6);
        assert!((scaled[0].1 - 0.6).abs() < 1e-6);
        assert!((scaled[1].1 - 0.4).abs() < 1e-6);
    }
}
