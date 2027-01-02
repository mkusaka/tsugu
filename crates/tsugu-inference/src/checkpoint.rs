//! Single-file and indexed Hugging Face Qwen2 checkpoints. Never execute model-provided code.
use crate::{
    gguf::{File, Source},
    Result,
};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

// The ordinary JSON object decoder silently replaces duplicate names.
// Reject them while iterating, before tensor membership is checked.
struct TensorMap(serde_json::Map<String, Value>);

impl<'de> serde::Deserialize<'de> for TensorMap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Names;
        impl<'de> serde::de::Visitor<'de> for Names {
            type Value = TensorMap;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a bounded map of distinct tensor names")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<TensorMap, A::Error> {
                let mut items = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if items.len() >= 32768 || items.contains_key(&key) {
                        return Err(serde::de::Error::custom("invalid tensor name table"));
                    }
                    items.insert(key, map.next_value()?);
                }
                Ok(TensorMap(items))
            }
        }
        d.deserialize_map(Names)
    }
}

#[derive(serde::Deserialize)]
struct WeightIndex {
    weight_map: TensorMap,
    #[serde(default)]
    metadata: Value,
}

fn sidecar(path: &Path, limit: u64) -> Result<Value> {
    let file = std::fs::File::open(path).map_err(|_| "missing checkpoint sidecar")?;
    let info = file
        .metadata()
        .map_err(|_| "checkpoint sidecar unavailable")?;
    if !info.is_file() || info.len() > limit {
        return Err("invalid sidecar size".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read sidecar")?;
    if bytes.len() > limit as usize {
        return Err("sidecar too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid sidecar JSON".into())
}

fn header(model: &mut std::fs::File, size: usize) -> Result<Vec<u8>> {
    let mut length = [0; 8];
    model
        .read_exact(&mut length)
        .map_err(|_| "missing header")?;
    let len = u64::from_le_bytes(length);
    if len > 16 << 20 || len + 8 > size as u64 {
        return Err("invalid header length".into());
    }
    let mut bytes = vec![0; 8 + len as usize];
    bytes[..8].copy_from_slice(&length);
    model
        .read_exact(&mut bytes[8..])
        .map_err(|_| "truncated header")?;
    Ok(bytes)
}

pub(crate) fn load(path: &Path, mut model: std::fs::File, size: usize) -> Result<File> {
    let bytes = header(&mut model, size)?;
    let config = sidecar(&path.with_file_name("config.json"), 1 << 20)?;
    let tokenizer = sidecar(&path.with_file_name("tokenizer.json"), 32 << 20)?;
    read_tensors(
        &bytes,
        &config,
        &tokenizer,
        Source::Paged(Arc::new(std::sync::Mutex::new(model))),
        size,
    )
}

// Use one open handle per shard. Bound file descriptors, aggregate bytes
// and the number of tensors independently of the index metadata.
pub(crate) fn indexed(path: &Path, index: std::fs::File) -> Result<File> {
    let mut raw = Vec::new();
    index
        .take((4 << 20) + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "index read failed")?;
    if raw.len() > 4 << 20 {
        return Err("oversized checkpoint index".into());
    }
    let index: WeightIndex =
        serde_json::from_slice(&raw).map_err(|_| "invalid checkpoint index")?;
    let weights = &index.weight_map.0;
    if weights.is_empty() {
        return Err("invalid indexed tensor count".into());
    }
    let mut shards = std::collections::BTreeSet::new();
    for value in weights.values() {
        let name = text(value)?;
        if !name.ends_with(".safetensors")
            || name.starts_with('.')
            || name.len() > 255
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("expected sibling shard name".into());
        }
        shards.insert(name);
        if shards.len() > 64 {
            return Err("too many checkpoint shards".into());
        }
    }
    let config = sidecar(&path.with_file_name("config.json"), 1 << 20)?;
    let tokenizer = sidecar(&path.with_file_name("tokenizer.json"), 32 << 20)?;
    let mut file = metadata(&config, &tokenizer)?;
    let mut remaining = 8_u64 << 30;
    let mut count = 0;
    let mut total = 0_u64;
    for name in shards {
        let part = path.with_file_name(name);
        if !part.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("missing or nonregular checkpoint shard".into());
        }
        let mut source = std::fs::File::open(part).map_err(|_| "cannot open checkpoint shard")?;
        let info = source.metadata().map_err(|_| "missing shard metadata")?;
        if !info.is_file() || info.len() > remaining {
            return Err("invalid aggregate checkpoint size".into());
        }
        remaining -= info.len();
        let size = usize::try_from(info.len()).map_err(|_| "shard too large")?;
        let bytes = header(&mut source, size)?;
        total += info.len() - bytes.len() as u64;
        count += populate(
            &mut file,
            &bytes,
            Source::Paged(Arc::new(std::sync::Mutex::new(source))),
            size,
            Some((weights, name)),
        )?;
    }
    if count != weights.len() {
        return Err("missing indexed tensors".into());
    }
    if let Some(n) = index.metadata.get("total_size") {
        if number(n)? != total {
            return Err("wrong indexed data size".into());
        }
    }
    finish(file, &config)
}

fn number(v: &Value) -> Result<u64> {
    v.as_u64().ok_or_else(|| "missing integer".to_owned())
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(|| "missing string".to_owned())
}

fn tensor_name(name: &str) -> Result<String> {
    match name {
        "model.embed_tokens.weight" => return Ok("token_embd.weight".into()),
        "model.norm.weight" => return Ok("output_norm.weight".into()),
        "lm_head.weight" => return Ok("output.weight".into()),
        _ => {}
    }
    let (layer, rest) = name
        .strip_prefix("model.layers.")
        .and_then(|s| s.split_once('.'))
        .ok_or("unrecognized tensor")?;
    let idx: usize = layer.parse().map_err(|_| "invalid layer index")?;
    let (part, param) = rest.rsplit_once('.').ok_or("invalid tensor name")?;
    if let Some(name) = part.strip_prefix("mlp.experts.") {
        let (id, projection) = name.split_once('.').ok_or("invalid expert")?;
        let expert: usize = id.parse().map_err(|_| "invalid expert index")?;
        let op = match projection {
            "up_proj" => "up",
            "gate_proj" => "gate",
            "down_proj" => "down",
            _ => return Err("invalid expert projection".into()),
        };
        return Ok(format!("blk.{idx}.expert.{expert}.ffn_{op}.{param}"));
    }
    let key = match part {
        "mlp.shared_expert.gate_proj" => "shared.ffn_gate",
        "mlp.shared_expert.up_proj" => "shared.ffn_up",
        "mlp.shared_expert.down_proj" => "shared.ffn_down",
        "mlp.gate" => "router",
        "mlp.shared_expert_gate" => "shared_router",
        "self_attn.q_proj" => "attn_q",
        "self_attn.k_proj" => "attn_k",
        "self_attn.v_proj" => "attn_v",
        "self_attn.o_proj" => "attn_output",
        "input_layernorm" => "attn_norm",
        "post_attention_layernorm" => "ffn_norm",
        "mlp.up_proj" => "ffn_up",
        "mlp.gate_proj" => "ffn_gate",
        "mlp.down_proj" => "ffn_down",
        _ => return Err("unsupported projection".into()),
    };
    Ok(format!("blk.{idx}.{key}.{param}"))
}

#[cfg(test)]
fn parse(bytes: Vec<u8>, config: &Value, tokenizer: &Value) -> Result<File> {
    let bytes = Arc::new(bytes);
    read_tensors(
        &bytes,
        config,
        tokenizer,
        Source::Memory(bytes.clone()),
        bytes.len(),
    )
}

fn read_tensors(
    bytes: &[u8],
    config: &Value,
    tokenizer: &Value,
    data: Source,
    file_size: usize,
) -> Result<File> {
    let mut file = metadata(config, tokenizer)?;
    populate(&mut file, bytes, data, file_size, None)?;
    finish(file, config)
}

fn metadata(config: &Value, tokenizer: &Value) -> Result<File> {
    if !matches!(text(&config["model_type"])?, "qwen2" | "qwen2_moe")
        || config["use_sliding_window"] == true
        || !config["rope_scaling"].is_null()
        || config["hidden_act"].as_str().unwrap_or("silu") != "silu"
    {
        return Err("unsupported Qwen configuration".into());
    }
    let mut file = File::default();
    if config["model_type"] == "qwen2_moe" {
        for key in [
            "num_experts",
            "num_experts_per_tok",
            "moe_intermediate_size",
            "shared_expert_intermediate_size",
        ] {
            file.numbers.insert(key.to_owned(), number(&config[key])?);
        }
        file.numbers.insert(
            "norm_topk_prob".into(),
            u64::from(config["norm_topk_prob"] == true),
        );
    }
    for (key, value) in [
        ("general.architecture", "qwen2"),
        ("tokenizer.ggml.model", "gpt2"),
        ("tokenizer.ggml.pre", "qwen2"),
    ] {
        file.strings.insert(key.into(), value.into());
    }
    for (key, source) in [
        ("qwen2.block_count", "num_hidden_layers"),
        ("qwen2.embedding_length", "hidden_size"),
        ("qwen2.feed_forward_length", "intermediate_size"),
        ("qwen2.context_length", "max_position_embeddings"),
        ("qwen2.attention.head_count", "num_attention_heads"),
        ("qwen2.attention.head_count_kv", "num_key_value_heads"),
        ("tokenizer.ggml.bos_token_id", "bos_token_id"),
        ("tokenizer.ggml.eos_token_id", "eos_token_id"),
    ] {
        file.numbers.insert(key.into(), number(&config[source])?);
    }
    for (key, source) in [
        ("qwen2.rope.freq_base", "rope_theta"),
        ("qwen2.attention.layer_norm_rms_epsilon", "rms_norm_eps"),
    ] {
        let n = config[source].as_f64().ok_or("invalid Qwen constant")? as f32;
        file.numbers.insert(key.into(), n.to_bits() as u64);
    }
    let vocab = number(&config["vocab_size"])?;
    if !(1..=262144).contains(&vocab) {
        return Err("invalid vocabulary size".into());
    }
    let model = &tokenizer["model"];
    if model["type"] != "BPE" {
        return Err("expected BPE tokenizer".into());
    }
    let mut tokens = vec![String::new(); vocab as usize];
    let mut assign = |token: &str, id: u64| -> Result<()> {
        let value = tokens.get_mut(id as usize).ok_or("invalid token ID")?;
        if token.is_empty() || token.len() > 65536 || (!value.is_empty() && value != token) {
            return Err("invalid token".into());
        }
        *value = token.to_owned();
        Ok(())
    };
    for (token, id) in model["vocab"].as_object().ok_or("missing vocabulary")? {
        assign(token, number(id)?)?;
    }
    if let Some(added) = tokenizer["added_tokens"].as_array() {
        for tok in added {
            assign(text(&tok["content"])?, number(&tok["id"])?)?;
        }
    }
    let mut merges = Vec::new();
    for pair in model["merges"].as_array().ok_or("missing merges")? {
        merges.push(match pair.as_array().map(Vec::as_slice) {
            Some([a, b]) => format!("{} {}", text(a)?, text(b)?),
            Some(_) => return Err("invalid merge pair".into()),
            None => text(pair)?.to_owned(),
        });
    }
    file.lists.insert("tokenizer.ggml.tokens".into(), tokens);
    file.lists.insert("tokenizer.ggml.merges".into(), merges);

    Ok(file)
}

fn finish(file: File, config: &Value) -> Result<File> {
    if config["tie_word_embeddings"] != true && !file.has("output.weight") {
        return Err("missing independent output head".into());
    }
    Ok(file)
}

fn populate(
    file: &mut File,
    bytes: &[u8],
    data: Source,
    file_size: usize,
    index: Option<(&serde_json::Map<String, Value>, &str)>,
) -> Result<usize> {
    let len = u64::from_le_bytes(bytes.get(..8).ok_or("missing header")?.try_into().unwrap());
    if len > 16 << 20 || len == 0 {
        return Err("invalid header length".into());
    }
    let base = 8 + len as usize;
    let TensorMap(tensors) = serde_json::from_slice(bytes.get(8..base).ok_or("truncated header")?)
        .map_err(|_| "bad tensor metadata")?;
    let mut ranges = Vec::new();
    for (key, tensor) in &tensors {
        if key == "__metadata__" {
            continue;
        }
        if let Some((weights, shard)) = index {
            if weights.get(key).and_then(Value::as_str) != Some(shard) {
                return Err("unexpected tensor in shard".into());
            }
        }
        let kind = match text(&tensor["dtype"])? {
            "F32" => 0,
            "F16" => 1,
            "BF16" => 30,
            _ => return Err("unsupported tensor dtype".into()),
        };
        let shape = tensor["shape"].as_array().ok_or("invalid shape")?;
        let (rows, cols) = match shape.as_slice() {
            [n] => (1, number(n)?),
            [m, n] => (number(m)?, number(n)?),
            _ => return Err("invalid shape rank".into()),
        };
        if !(1..=262144).contains(&cols) || !(1..=262144).contains(&rows) {
            return Err("invalid shape size".into());
        }
        let offsets = tensor["data_offsets"].as_array().ok_or("invalid offsets")?;
        let [start, end] = offsets.as_slice() else {
            return Err("expected two offsets".into());
        };
        let (start, end) = (number(start)?, number(end)?);
        let size = rows * cols * if kind == 0 { 4 } else { 2 };
        if end.checked_sub(start) != Some(size) || end > (file_size - base) as u64 {
            return Err("tensor offsets out of bounds".into());
        }
        ranges.push((start, end));
        file.insert_dense(
            tensor_name(key)?,
            data.clone(),
            base + start as usize,
            kind,
            rows as usize,
            cols as usize,
        )?;
    }
    let count = ranges.len();
    ranges.sort_unstable();
    let mut cursor = 0;
    for (begin, end) in ranges {
        if begin != cursor {
            return Err("gap or overlapping data".into());
        }
        cursor = end;
    }
    if cursor != (file_size - base) as u64 {
        return Err("trailing tensor data".into());
    }
    Ok(count)
}

#[cfg(any(test, feature = "probes"))]
pub(crate) fn probe(bytes: &[u8]) {
    if bytes.len() <= 65536 {
        let mut metadata = File::default();
        let _ = populate(
            &mut metadata,
            bytes,
            Source::Memory(Arc::new(bytes.to_vec())),
            bytes.len(),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata() -> (Value, Value) {
        let vocab: serde_json::Map<_, _> = crate::tokenizer::byte_alphabet()
            .into_iter()
            .enumerate()
            .map(|(i, c)| (c.to_string(), json!(i)))
            .collect();
        let config = json!({
            "model_type":"qwen2","hidden_size":4,"num_attention_heads":2,
            "num_key_value_heads":1,"intermediate_size":4,"num_hidden_layers":1,
            "max_position_embeddings":64,"vocab_size":256,"bos_token_id":1,
            "eos_token_id":0,"rms_norm_eps":0.000001,"rope_theta":1000000.0,
            "tie_word_embeddings":true
        });
        let tokenizer = json!({"model":{"type":"BPE","vocab":vocab,"merges":[]}});
        (config, tokenizer)
    }
    fn fixture(moe: bool) -> Vec<u8> {
        let mut entries = serde_json::Map::new();
        let mut data = Vec::new();
        let mut insert = |name: &str, shape: &[usize]| {
            let start = data.len();
            for i in 0..shape.iter().product::<usize>() {
                let high = if name == "model.embed_tokens.weight" {
                    i == 4 * 120
                } else {
                    name.contains("norm")
                };
                data.extend((if high { 0x3f80u16 } else { 0u16 }).to_le_bytes());
            }
            entries.insert(
                name.to_owned(),
                json!({"shape":shape,"dtype":"BF16","data_offsets":[start,data.len()]}),
            );
        };
        insert("model.embed_tokens.weight", &[256, 4]);
        insert("model.norm.weight", &[4]);
        for layer in ["input_layernorm", "post_attention_layernorm"] {
            insert(&format!("model.layers.0.{layer}.weight"), &[4]);
        }
        for (part, n) in [("q", 4), ("k", 2), ("v", 2), ("o", 4)] {
            let key = format!("model.layers.0.self_attn.{part}_proj");
            insert(&format!("{key}.weight"), &[n, 4]);
            if part != "o" {
                insert(&format!("{key}.bias"), &[n]);
            }
        }
        let layers = if moe {
            insert("model.layers.0.mlp.gate.weight", &[2, 4]);
            insert("model.layers.0.mlp.shared_expert_gate.weight", &[1, 4]);
            vec!["experts.0.", "experts.1.", "shared_expert."]
        } else {
            vec![""]
        };
        for prefix in layers {
            for p in ["gate", "up", "down"] {
                insert(
                    &format!("model.layers.0.mlp.{prefix}{p}_proj.weight"),
                    &[4, 4],
                );
            }
        }
        let header = serde_json::to_vec(&entries).unwrap();
        let mut file = (header.len() as u64).to_le_bytes().to_vec();
        file.extend(header);
        file.extend(data);
        file
    }
    fn attention_model() -> crate::Model {
        let (config, tokenizer) = metadata();
        let mut bytes = fixture(false);
        let base = 8 + u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let header: Value = serde_json::from_slice(&bytes[8..base]).unwrap();
        // The final y sees earlier x tokens via uniform attention. Losing or
        // double-counting a batch changes the score even with the same argmax.
        for (key, index) in [
            ("model.embed_tokens.weight", 4 * 121 + 1),
            ("model.layers.0.self_attn.v_proj.weight", 0),
            ("model.layers.0.self_attn.o_proj.weight", 0),
        ] {
            let offset = header[key]["data_offsets"][0].as_u64().unwrap() as usize;
            let start = base + offset + 2 * index;
            bytes[start..start + 2].copy_from_slice(&0x3f80u16.to_le_bytes());
        }
        crate::Model::from_file(parse(bytes, &config, &tokenizer).unwrap()).unwrap()
    }

    #[test]
    fn independent_projections_match_single_worker_bits() {
        let (config, tokenizer) = metadata();
        let mut bytes = fixture(false);
        let base = 8 + u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        // Distinguish the attention and gate branches with nonzero BF16 weights.
        for (i, value) in bytes[base..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let weight = (i * 13 % 31) as f32 / 16.0 - 0.9375;
            value.copy_from_slice(&weight.to_le_bytes()[2..]);
        }
        let model = crate::Model::from_file(parse(bytes, &config, &tokenizer).unwrap()).unwrap();
        let run = |workers| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| {
                    let mut cache = crate::Cache::default();
                    let prompt = model
                        .decoder
                        .batch(&[120, 121, 33], &mut cache, true, &|| false)
                        .unwrap();
                    let decode = model.decoder.step(40, &mut cache, true, &|| false).unwrap();
                    prompt
                        .into_iter()
                        .chain(decode)
                        .map(f32::to_bits)
                        .collect::<Vec<_>>()
                })
        };
        assert_eq!(run(1), run(4));
    }

    #[test]
    fn tiled_prefill_with_or_without_logits_preserves_next_step() {
        let model = attention_model();
        let decoder = &model.decoder;
        // The first x can affect both the last y in this tile and a later
        // y through attention. Compare to a fresh sequential computation.
        for len in [1, 3, 4, 5, 16, 32] {
            let mut ids = vec![121; len];
            ids[0] = 120;
            let mut full = crate::Cache::default();
            let mut last = Vec::new();
            for &id in &ids {
                last = decoder.step(id, &mut full, true, &|| false).unwrap();
            }
            let next = decoder.step(121, &mut full, true, &|| false).unwrap();
            assert!(next[120] > 0.0);
            for logits in [false, true] {
                let mut tiled = crate::Cache::default();
                let result = decoder.batch(&ids, &mut tiled, logits, &|| false).unwrap();
                assert_eq!(tiled.len, len);
                if logits {
                    assert_eq!(result, last);
                } else {
                    assert!(result.is_empty());
                }
                assert_eq!(
                    decoder.step(121, &mut tiled, true, &|| false).unwrap(),
                    next
                );
            }
        }
    }

    #[test]
    fn interrupted_final_tile_becomes_intermediate_on_extension() {
        let model = attention_model();
        let scoped = model.scoped("editing", "rust");
        let mut ids = vec![121; crate::PREFILL_TILE];
        ids[0] = 120;
        // The single layer has appended K/V, but has yet to compute the
        // output projection. Appending a token makes that projection unused.
        let calls = std::cell::Cell::new(0);
        let interrupted = scoped.acquire(ids.clone(), &|| {
            calls.set(calls.get() + 1);
            calls.get() > 1
        });
        assert!(matches!(interrupted, Err(ref e) if e == "cancelled"));
        assert!(model
            .slot
            .lock()
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .cache
            .interrupted());
        ids.push(121);
        let cold = model.scoped("", "");
        let expected = cold.acquire(ids.clone(), &|| false).unwrap();
        let resumed = scoped.acquire(ids, &|| false).unwrap();
        let resumed = resumed.entry.as_ref().unwrap();
        assert_eq!(resumed.cache.len, crate::PREFILL_TILE + 1);
        assert_eq!(resumed.logits, expected.entry.as_ref().unwrap().logits);
    }

    #[test]
    fn no_progress_halves_tiles_until_one_and_resets_after_success() {
        let model = attention_model();
        let scoped = model.scoped("doc", "rust");
        let ids = [vec![120usize; 32], vec![121; 16]].concat();
        let expected = model
            .scoped("", "")
            .acquire(ids.clone(), &|| false)
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .logits
            .clone();
        for tile in [16, 8, 4, 2, 1, 1] {
            assert!(matches!(scoped.acquire(ids.clone(),&||true),Err(e) if e=="cancelled"));
            let slot = model.slot.lock().unwrap();
            let entry = slot.entry.as_ref().unwrap();
            assert_eq!(entry.tile, tile);
            assert!(entry.ids.is_empty() && entry.logits.is_empty());
        }
        let resumed = scoped.acquire(ids, &|| false).unwrap();
        let entry = resumed.entry.as_ref().unwrap();
        assert_eq!(entry.tile, 32);
        assert_eq!(entry.logits.len(), expected.len());
        assert!(entry
            .logits
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn partial_progress_keeps_tile_and_backoff_is_scope_local() {
        use std::cell::Cell;
        let model = attention_model();
        let scoped = model.scoped("doc", "rust");
        let ids = [vec![120usize; 32], vec![121; 16]].concat();
        // Determine the exact checkpoint count for one complete non-final
        // tile without depending on wall time or a specific number of layers.
        let checks = Cell::new(0);
        model
            .decoder
            .batch(&ids[..16], &mut crate::Cache::default(), false, &|| {
                checks.set(checks.get() + 1);
                false
            })
            .unwrap();
        let interrupt = |session: &crate::Scoped<'_>, budget: usize| {
            let seen = Cell::new(0);
            let result = session.acquire(ids.clone(), &|| {
                seen.set(seen.get() + 1);
                seen.get() > budget
            });
            assert!(matches!(result,Err(e) if e=="cancelled"));
            let slot = model.slot.lock().unwrap();
            let entry = slot.entry.as_ref().unwrap();
            assert_eq!(entry.ids.len(), entry.cache.len);
            (entry.tile, entry.ids.len())
        };
        assert_eq!(interrupt(&scoped, 0), (16, 0));
        assert_eq!(interrupt(&scoped, checks.get()), (16, 16));
        assert_eq!(interrupt(&scoped, 0), (8, 16));
        assert_eq!(interrupt(&scoped, checks.get()), (8, 24));
        let expected = model
            .scoped("", "")
            .acquire(ids.clone(), &|| false)
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .logits
            .clone();
        let resumed = scoped.acquire(ids.clone(), &|| false).unwrap();
        assert_eq!(resumed.entry.as_ref().unwrap().logits, expected);
        drop(resumed);
        scoped.clear();
        assert_eq!(interrupt(&scoped, 0), (16, 0));
        assert_eq!(interrupt(&scoped, 0), (8, 0));
        assert_eq!(interrupt(&model.scoped("other", "rust"), 0), (16, 0));
        assert_eq!(interrupt(&model.scoped("other", "text"), 0), (16, 0));
        scoped.clear();
        assert_eq!(interrupt(&scoped, 0), (16, 0));
        let result = scoped.acquire(ids, &|| {
            scoped.clear();
            true
        });
        assert!(matches!(result,Err(e) if e=="cancelled"));
        assert!(model.slot.lock().unwrap().entry.is_none());
    }

    #[test]
    fn short_requests_finish_one_prompt_by_resuming_attention_and_output() {
        let model = attention_model();
        let scope = model.scoped("doc", "rust");
        let ids = [120, 120, 121, 121, 120, 121];
        let reference = |ids: &[usize]| {
            scope
                .prefill(ids, &mut crate::Cache::default(), &|| false)
                .unwrap()
        };
        let attempt = |ids: &[usize], budget| {
            let seen = std::cell::Cell::new(0);
            let lease = scope.acquire(ids.to_vec(), &|| {
                seen.set(seen.get() + 1);
                seen.get() > budget
            })?;
            Ok::<_, String>(lease.entry.as_ref().unwrap().logits.clone())
        };
        // This single-block model polls twice for attention, twice for
        // feed-forward and twice around the final vocabulary projection.
        for _ in 0..2 {
            assert_eq!(attempt(&ids, 2).unwrap_err(), "cancelled");
        }
        assert_eq!(attempt(&ids, 2).unwrap(), reference(&ids));
        for index in [0, 3, 5] {
            scope.clear();
            assert_eq!(attempt(&ids, 2).unwrap_err(), "cancelled");
            let mut changed = ids;
            changed[index] ^= 1;
            assert_eq!(attempt(&changed, usize::MAX).unwrap(), reference(&changed));
        }
        scope.clear();
        assert_eq!(attempt(&ids, 2).unwrap_err(), "cancelled");
        scope.clear();
        assert_eq!(attempt(&ids, 2).unwrap_err(), "cancelled");
    }

    #[test]
    fn one_projection_at_a_time_preserves_only_the_matching_tile() {
        let model = attention_model();
        let ids = [120, 121, 120, 120];
        let run = |doc, ids: &[usize], budget| {
            let seen = std::cell::Cell::new(0);
            model
                .scoped(doc, "kana")
                .acquire(ids.to_vec(), &|| {
                    seen.set(seen.get() + 1);
                    seen.get() > budget
                })
                .map(|lease| lease.entry.as_ref().unwrap().logits.clone())
        };
        let cold = run("", &ids, usize::MAX).unwrap();
        // Four successive one-poll budgets must cross QKV, the attention
        // output, the dense activation, and its down projection. Previously
        // a slow QKV or up projection would restart on every attempt.
        for _ in 0..4 {
            assert_eq!(run("doc", &ids, 1).unwrap_err(), "cancelled");
        }
        assert_eq!(run("doc", &ids, 2).unwrap(), cold);

        for stop in [1, 3, 5] {
            let changed = [121, 121, 120, 120];
            model.scoped("doc", "kana").clear();
            assert_eq!(run("doc", &ids, stop).unwrap_err(), "cancelled");
            let bytes = || {
                model
                    .slot
                    .lock()
                    .unwrap()
                    .entry
                    .as_ref()
                    .unwrap()
                    .cache
                    .allocated()
            };
            let saved = bytes();
            assert_eq!(run("doc", &ids, 0).unwrap_err(), "cancelled");
            assert_eq!(bytes(), saved);
            assert_eq!(
                run("doc", &changed, usize::MAX).unwrap(),
                run("", &changed, usize::MAX).unwrap()
            );
            model.scoped("doc", "kana").clear();
            assert_eq!(run("doc", &ids, stop).unwrap_err(), "cancelled");
            assert_eq!(run("other", &ids, 6 - stop).unwrap_err(), "cancelled");
            assert_eq!(run("other", &ids, usize::MAX).unwrap(), cold);
        }
    }

    #[test]
    fn staged_tail_requires_the_same_committed_prefix_and_scope() {
        let model = attention_model();
        let ids = [vec![120usize; 32], vec![121; 6]].concat();
        let run = |doc, prompt: &[usize], budget| {
            let count = std::cell::Cell::new(0);
            model
                .scoped(doc, "kana")
                .acquire(prompt.to_vec(), &|| {
                    count.set(count.get() + 1);
                    count.get() > budget
                })
                .map(|lease| lease.entry.as_ref().unwrap().logits.clone())
        };
        let mut changed = ids.clone();
        changed[0] = 121;
        let cold = run("", &changed, usize::MAX).unwrap();
        assert_ne!(cold, run("", &ids, usize::MAX).unwrap());
        // A complete first tile and attention for the second one fit.
        assert_eq!(run("a", &ids, 6).unwrap_err(), "cancelled");
        assert_eq!(run("a", &changed, usize::MAX).unwrap(), cold);
        model.scoped("a", "kana").clear();
        assert_eq!(run("a", &ids, 6).unwrap_err(), "cancelled");
        assert_eq!(run("b", &ids, 6).unwrap_err(), "cancelled");
        assert_eq!(
            run("b", &ids, 4).unwrap(),
            run("", &ids, usize::MAX).unwrap()
        );
    }

    #[test]
    fn late_lease_drop_preserves_a_newer_interrupted_prompt() {
        let model = attention_model();
        let scope = model.scoped("doc", "kana");
        let ids = [121, 121, 120];
        let run = |budget| {
            let polls = std::cell::Cell::new(0);
            scope
                .acquire(ids.to_vec(), &|| {
                    polls.set(polls.get() + 1);
                    polls.get() > budget
                })
                .map(|lease| lease.entry.as_ref().unwrap().logits.clone())
        };
        // Keep the older lease alive until the newer request has saved its
        // attention residual. The join fixes the order without sleeps.
        let old = scope.acquire(vec![120, 120, 121], &|| false).unwrap();
        std::thread::scope(|threads| {
            let newer = threads.spawn(|| run(2));
            assert_eq!(newer.join().unwrap().unwrap_err(), "cancelled");
        });
        drop(old);
        // Four checks suffice for feed-forward and output, but not a restart.
        let expected = scope
            .prefill(&ids, &mut crate::Cache::default(), &|| false)
            .unwrap();
        assert_eq!(run(4).unwrap(), expected);
    }

    #[test]
    fn resumed_logits_match_cold_at_every_prefill_checkpoint() {
        let model = attention_model();
        let scoped = model.scoped("doc", "rust");
        let ids = [vec![120usize; 32], vec![121; 16]].concat();
        let run = |budget: usize| {
            let checks = std::cell::Cell::new(0);
            let cancel = || {
                checks.set(checks.get() + 1);
                checks.get() > budget
            };
            let result = scoped
                .acquire(ids.clone(), &cancel)
                .map(|lease| lease.entry.as_ref().unwrap().logits.clone());
            (result, checks.get())
        };
        let (cold, count) = run(usize::MAX);
        let expected = cold.unwrap();
        assert!(count > 0 && expected[120] > 0.1);
        for budget in 0..count {
            scoped.clear();
            assert_eq!(run(budget).0.unwrap_err(), "cancelled");
            let got = run(usize::MAX).0.unwrap();
            assert_eq!(got.len(), expected.len());
            for (a, b) in got.iter().zip(&expected) {
                assert!((a - b).abs() < 1e-5, "checkpoint {budget}");
            }
        }
    }

    fn cycle_model(eos: u8, gain: f32) -> crate::Model {
        let (mut config, tokenizer) = metadata();
        config["eos_token_id"] = json!(eos);
        let bytes = fixture(false);
        let base = 8 + u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let mut header: Value = serde_json::from_slice(&bytes[8..base]).unwrap();
        let mut data = bytes[base..].to_vec();
        let mut output = vec![0; 256 * 4 * 2];
        data[..output.len()].fill(0);
        // One-hot embeddings and a deterministic transition matrix emit
        // the repeating source expression a+b; a wrong draft must rewind.
        for (i, &id) in b"a+b;".iter().enumerate() {
            let position = (id as usize * 4 + i) * 2;
            data[position + 1] = 0x3f;
            data[position] = 0x80;
            let next = b"a+b;"[(i + 1) % 4] as usize;
            let out = (next * 4 + i) * 2;
            output[out..out + 2].copy_from_slice(&gain.to_le_bytes()[2..]);
        }
        // A kana prompt ends in U+EE01. Give its final byte the same
        // embedding as 'a' so conversion follows the same test cycle.
        let end = usize::from(*"\u{ee01}".as_bytes().last().unwrap()) * 4 * 2;
        data[end..end + 2].copy_from_slice(&0x3f80u16.to_le_bytes());
        header["lm_head.weight"] = json!({"shape":[256,4],"dtype":"BF16","data_offsets":[data.len(),data.len()+output.len()]});
        let json = serde_json::to_vec(&header).unwrap();
        let mut weights = (json.len() as u64).to_le_bytes().to_vec();
        weights.extend(json);
        weights.extend(data);
        weights.extend(output);
        crate::Model::from_file(parse(weights, &config, &tokenizer).unwrap()).unwrap()
    }

    #[test]
    fn branching_rerank_matches_independent_attention_scores_across_groups() {
        let model = attention_model();
        let scope = model.scoped("document", "kana");
        let candidates: Vec<_> = ["xyx", "x", "xy", "yxx", "yy", "xyy", "xx"]
            .into_iter()
            .cycle()
            .take(35)
            .map(str::to_owned)
            .collect();
        let prompt = model
            .tokenizer
            .encode(&model.kana_prompt.build("", "x").unwrap());
        let mut expected = Vec::new();
        for candidate in &candidates {
            let mut cache = crate::Cache::default();
            let mut logits = scope.prefill(&prompt, &mut cache, &|| false).unwrap();
            let mut score = 0.;
            for token in model.tokenizer.encode(candidate) {
                score += logits[token] - crate::logsumexp(&logits);
                logits = model
                    .decoder
                    .step(token, &mut cache, true, &|| false)
                    .unwrap();
            }
            score += logits[model.tokenizer.eos] - crate::logsumexp(&logits);
            expected.push((score, candidate.clone()));
        }
        expected.sort_by(|a, b| b.0.total_cmp(&a.0));
        let order: Vec<_> = expected
            .into_iter()
            .map(|(_, candidate)| candidate)
            .collect();
        let checks = std::cell::Cell::new(0);
        assert_eq!(
            scope
                .rerank("", "x", &candidates, &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > 60
                })
                .unwrap_err(),
            "cancelled"
        );
        assert_eq!(
            scope.rerank("", "x", &candidates, &|| false).unwrap(),
            order
        );
    }

    #[test]
    fn ambiguous_first_tokens_preserve_the_current_lease() {
        let model = attention_model();
        let scope = model.scoped("document", "kana");
        let rank = |options: &[&str]| {
            let candidates: Vec<_> = options.iter().map(|s| (*s).to_owned()).collect();
            scope.confident_candidate("", "x", &candidates, &|| false)
        };
        let revision = || model.slot.lock().unwrap().revision;
        let before = revision();
        assert_eq!(rank(&["yx", "xx", "xy", "yy"]), None);
        assert_eq!(revision(), before);
        rank(&["yx", "xx", "xy"]);
        assert_ne!(revision(), before);
    }

    #[test]
    fn interrupted_ranking_resumes_only_matching_branches() {
        use std::cell::Cell;
        let model = attention_model();
        let scope = model.scoped("document", "kana");
        let mut candidates = ["xyx", "xx", "xy", "yxx", "yy", "xyy", "xx"].map(str::to_owned);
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
        scope.rerank("", "x", &candidates, &|| false).unwrap();
        let expected = scores();
        scope.clear();
        let prompt = model
            .tokenizer
            .encode(&model.kana_prompt.build("", "x").unwrap());
        drop(scope.acquire(prompt, &|| false).unwrap());
        // Two successful decoder checks cannot finish even one token.
        let attempt = |items: &[String]| {
            let polls = Cell::new(0);
            scope.rerank("", "x", items, &|| {
                polls.set(polls.get() + 1);
                polls.get() > items.len() + 3
            })
        };
        assert_eq!(attempt(&candidates).unwrap_err(), "cancelled");
        assert!(scores().is_empty());
        let changed = ["yyx", "xyy"].map(str::to_owned);
        assert_eq!(attempt(&changed).unwrap_err(), "cancelled");
        assert!(scores().is_empty());
        for retry in 1..=48 {
            candidates.rotate_left(1);
            match attempt(&candidates) {
                Ok(order) => {
                    assert!(retry > 3);
                    assert_eq!(scores(), expected);
                    assert_eq!(
                        order,
                        model.rerank("", "x", &candidates, &|| false).unwrap()
                    );
                    return;
                }
                Err(error) => assert_eq!(error, "cancelled"),
            }
        }
        panic!("ranking made no progress across short requests");
    }

    #[test]
    fn ranking_cache_caps_distinct_scores_and_drops_them_on_edits() {
        let model = attention_model();
        let scope = model.scoped("document", "kana");
        let retained = || {
            let slot = model.slot.lock().unwrap();
            slot.entry.as_ref().map_or(0, |e| e.likelihoods.len())
        };
        let candidates: Vec<_> = ('A'..='z').map(|c| c.to_string()).collect();
        scope.rerank("", "x", &candidates, &|| false).unwrap();
        assert_eq!(retained(), 32);
        scope.rerank("", "y", &["x".into()], &|| false).unwrap();
        assert_eq!(retained(), 1);
        scope.clear();
        assert_eq!(retained(), 0);
    }

    #[test]
    fn certified_last_place_never_caches_a_partial_likelihood() {
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        assert_eq!(scope.convert("", "x", 24, &|| false).unwrap(), "+b");
        let saved = |candidate: &str| {
            let slot = model.slot.lock().unwrap();
            slot.entry
                .as_ref()
                .unwrap()
                .likelihoods
                .contains_key(&model.tokenizer.encode(candidate))
        };
        assert!(saved("+b"));
        for order in [["+b", "x"], ["x", "+b"]] {
            let options = order.map(str::to_owned);
            let checks = std::cell::Cell::new(0);
            let answer = scope
                .rerank("", "x", &options, &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > 4
                })
                .unwrap();
            assert_eq!(answer, ["+b", "x"]);
            assert_eq!(answer, model.rerank("", "x", &options, &|| false).unwrap());
            assert!(!saved("x"));
        }
        // A shared first token cannot settle the order. Adding a second
        // low-scoring alternative also requires the actual score for x.
        let options = ["+", "+b"].map(str::to_owned);
        assert_eq!(
            scope.rerank("", "x", &options, &|| false).unwrap(),
            model.rerank("", "x", &options, &|| false).unwrap()
        );
        assert!(saved("+"));
        let options = ["y", "+b", "x"].map(str::to_owned);
        assert_eq!(
            scope.rerank("", "x", &options, &|| false).unwrap(),
            ["+b", "y", "x"]
        );
        assert!(saved("x") && saved("y"));
        let oversized = ["+b".into(), "z".repeat(model.decoder.window)];
        assert!(scope.rerank("", "x", &oversized, &|| false).is_err());
    }

    #[test]
    fn ranking_reuses_only_the_unforked_greedy_prefix() {
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        for (extra, depth) in [("+by", 1), ("+y", 0), ("+", 0)] {
            scope.clear();
            let mut options = ["+bx", extra, "!"].map(str::to_owned);
            let expected = scope.rerank("", "x", &options, &|| false).unwrap();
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
            scope.clear();
            assert_eq!(scope.convert("", "x", 24, &|| false).unwrap(), "+b");
            // Interrupt the first projection. The snapshot must already
            // include '+' iff both alternatives continue with 'b'.
            let polls = std::cell::Cell::new(0);
            let result = scope.rerank("", "x", &options, &|| {
                polls.set(polls.get() + 1);
                polls.get() > options.len() + 1
            });
            assert_eq!(result.unwrap_err(), "cancelled");
            {
                let slot = model.slot.lock().unwrap();
                let entry = slot.entry.as_ref().unwrap();
                let rows = &entry.ranking.as_ref().unwrap().rows;
                assert_eq!(
                    rows.iter().map(|r| r.1).collect::<Vec<_>>(),
                    [depth, depth, 0]
                );
                assert_eq!(entry.cache.len, entry.ids.len() + depth);
            }
            assert_eq!(
                scope.rerank("", "x", &options, &|| false).unwrap(),
                expected
            );
            let saved = scores();
            for item in &options[..2] {
                let path = model.tokenizer.encode(item);
                assert_eq!(saved[&path], reference[&path]);
            }
            options.reverse();
            assert_eq!(
                scope.rerank("", "x", &options, &|| false).unwrap(),
                model.rerank("", "x", &options, &|| false).unwrap()
            );
        }
    }

    #[test]
    fn weakest_first_token_is_visited_last_across_retries() {
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        assert_eq!(scope.convert("", "x", 24, &|| false).unwrap(), "+b");
        // Force both spellings to be scored again. Token ID order would
        // visit the low-probability '!' branch before the winner.
        model
            .slot
            .lock()
            .unwrap()
            .entry
            .as_mut()
            .unwrap()
            .likelihoods
            .clear();
        let mut options = ["!", "+b"].map(str::to_owned);
        let polls = std::cell::Cell::new(0);
        let result = scope.rerank("", "x", &options, &|| {
            polls.set(polls.get() + 1);
            polls.get() > 5
        });
        assert_eq!(result.unwrap_err(), "cancelled");
        options.reverse();
        let order = scope.rerank("", "x", &options, &|| false).unwrap();
        assert_eq!(order, model.rerank("", "x", &options, &|| false).unwrap());
        let slot = model.slot.lock().unwrap();
        let scored = &slot.entry.as_ref().unwrap().likelihoods;
        assert!(scored.contains_key(&model.tokenizer.encode("+b")));
        assert!(!scored.contains_key(&model.tokenizer.encode("!")));
    }

    #[test]
    fn partial_last_place_proof_resumes_when_competitors_change() {
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        assert_eq!(scope.convert("", "x", 24, &|| false).unwrap(), "+b");
        scope.rerank("", "x", &["+xx".into()], &|| false).unwrap();
        let options = ["+x", "+b"].map(str::to_owned);
        let order = scope.rerank("", "x", &options, &|| false).unwrap();
        assert_eq!(order, model.rerank("", "x", &options, &|| false).unwrap());
        let path = model.tokenizer.encode("+x");
        {
            let slot = model.slot.lock().unwrap();
            let entry = slot.entry.as_ref().unwrap();
            assert!(!entry.likelihoods.contains_key(&path));
            assert_eq!(entry.ranking.as_ref().unwrap().rows[0].1, 1);
            assert_eq!(entry.cache.len, entry.ids.len() + 1);
        }
        // A repeated request should finish before any projection.
        let checks = std::cell::Cell::new(0);
        assert_eq!(
            scope
                .rerank("", "x", &options, &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > 4
                })
                .unwrap(),
            order
        );
        // The same unfinished path no longer ranks last. Resume it from
        // the proven prefix and cache its exact score through EOS.
        let changed = ["+xx", "+x"].map(str::to_owned);
        let result = scope.rerank("", "x", &changed, &|| false).unwrap();
        assert_eq!(result, ["+x", "+xx"]);
        assert_eq!(result, model.rerank("", "x", &changed, &|| false).unwrap());
        let slot = model.slot.lock().unwrap();
        let entry = slot.entry.as_ref().unwrap();
        assert!(entry.ranking.is_none());
        assert!(entry.likelihoods.contains_key(&path));
    }

    #[test]
    fn greedy_likelihood_requires_eos_and_matches_teacher_forcing() {
        let model = cycle_model(b';', 1.);
        let scope = model.scoped("doc", "kana");
        let mut cache = crate::Cache::default();
        let mut expected = 0.0;
        for (&input, &target) in b"a+b".iter().zip(b"+b;") {
            let logits = model
                .decoder
                .step(input.into(), &mut cache, true, &|| false)
                .unwrap();
            expected += logits[target as usize] - crate::logsumexp(&logits);
        }
        let score = || {
            let slot = model.slot.lock().unwrap();
            let entry = slot.entry.as_ref().unwrap();
            entry
                .likelihoods
                .get(&vec![b'+' as usize, b'b' as usize])
                .copied()
        };
        let run = |mode, limit| {
            scope
                .decode_tokens(vec![b'a' as usize], limit, &|| false, mode, |_| false)
                .unwrap()
        };
        assert!(run(crate::Decode::Completion, 3));
        assert_eq!(score(), None);
        scope.clear();
        assert!(!run(crate::Decode::Conversion(&[]), 2));
        assert_eq!(score(), None);
        assert!(run(crate::Decode::Conversion(&[]), 3));
        assert_eq!(score(), Some(expected));
    }

    #[test]
    fn complete_offer_can_seed_conversion_and_ranking_in_its_scope() {
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        let score = || {
            let slot = model.slot.lock().unwrap();
            slot.entry
                .as_ref()
                .unwrap()
                .likelihoods
                .get(&model.tokenizer.encode("+b"))
                .copied()
        };
        assert_eq!(scope.offer("", "x", &|| false).as_deref(), Some("+b"));
        assert_eq!(score(), None);
        let convert = |scope: &crate::Scoped<'_>, limit, budget| {
            let checks = std::cell::Cell::new(0);
            scope.convert("", "x", limit, &|| {
                checks.set(checks.get() + 1);
                checks.get() > budget
            })
        };
        assert_eq!(convert(&scope, 1, 3).unwrap(), "+");
        assert_eq!(score(), None);
        assert_eq!(convert(&scope, 24, 5).unwrap_err(), "cancelled");
        assert_eq!(score(), None);
        assert_eq!(convert(&scope, 24, 6).unwrap(), "+b");
        let promoted = score().unwrap();
        let options = ["x", "+b"].map(str::to_owned);
        let checks = std::cell::Cell::new(0);
        let order = scope
            .rerank("", "x", &options, &|| {
                checks.set(checks.get() + 1);
                checks.get() > 4
            })
            .unwrap();
        assert_eq!(order, ["+b", "x"]);
        let other = model.scoped("other", "kana");
        assert_eq!(convert(&other, 24, 6).unwrap_err(), "cancelled");
        assert_eq!(other.rerank("", "x", &options, &|| false).unwrap(), order);
        assert_eq!(score(), Some(promoted));
    }

    #[test]
    fn offer_abstention_does_not_stop_ungated_conversion() {
        let model = cycle_model(b';', 1.);
        let scope = model.scoped("doc", "kana");
        assert_eq!(scope.offer("", "x", &|| false), None);
        assert_eq!(scope.convert("", "x", 24, &|| false).unwrap(), "+b");
        assert_eq!(scope.offer("", "x", &|| false), None);
    }

    #[test]
    fn offer_retry_at_every_checkpoint_preserves_eos_and_isolation() {
        use std::cell::Cell;
        // a -> + -> b -> EOS. A high gain puts each decision above 95%.
        let model = cycle_model(b';', 8.);
        let scope = model.scoped("doc", "kana");
        let run = |session: &crate::Scoped<'_>, input: u8, budget: usize| {
            let seen = Cell::new(0);
            let mut text = String::new();
            let result = session.decode_tokens(
                vec![input.into()],
                24,
                &|| {
                    seen.set(seen.get() + 1);
                    seen.get() > budget
                },
                crate::Decode::Offer,
                |chunk| {
                    text.push_str(chunk);
                    false
                },
            );
            ((result, text), seen.get())
        };
        let (cold, checks) = run(&scope, b'a', usize::MAX);
        assert_eq!(cold, (Ok(true), "+b".to_string()));
        for budget in 0..checks {
            scope.clear();
            let ((result, _), _) = run(&scope, b'a', budget);
            assert_eq!(result.unwrap_err(), "cancelled");
            let (resumed, _) = run(&scope, b'a', usize::MAX);
            assert_eq!(resumed, cold, "checkpoint {budget}");
        }
        // Replaying two output tokens costs four checks. Two more
        // are enough to finish the final projection. Exercise every
        // boundary, including cancellation just after a projection.
        for budget in 6..checks {
            scope.clear();
            let mut completed = None;
            for attempt in 1..=12 {
                let (result, _) = run(&scope, b'a', budget);
                if result.0.is_ok() {
                    completed = Some(result);
                    assert!(attempt > 1);
                    break;
                }
                assert_eq!(result.0.unwrap_err(), "cancelled");
            }
            assert_eq!(completed.as_ref(), Some(&cold), "budget {budget}");
        }
        let (again, replay_checks) = run(&scope, b'a', usize::MAX);
        assert_eq!(again, cold);
        assert!(replay_checks < checks);
        for (doc, language) in [
            ("other", "kana"),
            ("other", "code"),
            ("", "code"),
            ("", "code"),
        ] {
            let (fresh, cost) = run(&model.scoped(doc, language), b'a', usize::MAX);
            assert_eq!(fresh, cold);
            assert_eq!(cost, checks);
        }
        assert_eq!(run(&scope, b'a', usize::MAX).0, cold);
        assert_eq!(run(&scope, b'+', usize::MAX).0, (Ok(true), "b".to_string()));
        assert_eq!(run(&scope, b'a', usize::MAX).0, cold);
        assert_eq!(scope.complete("a", "", 24, &|| false).unwrap(), "+b");
        assert_eq!(run(&scope, b'a', usize::MAX).0, cold);
        scope.clear();
        assert_eq!(run(&scope, b'a', usize::MAX).1, checks);
    }

    #[test]
    fn prompt_lookup_matches_greedy_on_hits_misses_and_rollback() {
        let model = cycle_model(0, 1.);
        for prompt in ["a+b;a+b;a", "a+b-b;a", "a"] {
            for n in [1, 2, 4, 9, 24] {
                let greedy = model.complete(prompt, "", n, &|| false).unwrap();
                let (text, stats) = crate::speculative::decode(&model, prompt, n).unwrap();
                assert_eq!(text, greedy);
                if n == 24 {
                    println!("prompt {prompt:?} {stats:?}");
                    assert!(stats.accepted > 0);
                    assert!(stats.passes < n);
                    if prompt == "a+b-b;a" {
                        assert!(stats.rejected > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn safe_tensor_to_greedy_decode() {
        let (config, tokenizer) = metadata();
        let model =
            crate::Model::from_file(parse(fixture(false), &config, &tokenizer).unwrap()).unwrap();
        assert_eq!(model.complete("x", "", 3, &|| false).unwrap(), "xxx");
    }
    #[test]
    fn paged_checkpoint_rejects_changed_or_missing_files() {
        let (config, tokenizer) = metadata();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tsugu-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("model.safetensors");
        std::fs::write(&path, fixture(false)).unwrap();
        assert!(crate::Model::load(&path).is_err());
        std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
        std::fs::write(dir.join("tokenizer.json"), tokenizer.to_string()).unwrap();
        let model = crate::Model::load(&path).unwrap();
        assert_eq!(model.complete("xx", "", 3, &|| false).unwrap(), "xxx");
        std::fs::File::create(&path).unwrap();
        assert!(model.complete("xx", "", 3, &|| false).is_err());
        drop(model);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn qwen_moe_dispatch_and_invalid_top_k() {
        let (mut config, tokenizer) = metadata();
        config["model_type"] = json!("qwen2_moe");
        config["num_experts"] = json!(2);
        config["num_experts_per_tok"] = json!(1);
        config["moe_intermediate_size"] = json!(4);
        config["shared_expert_intermediate_size"] = json!(4);
        let model =
            crate::Model::from_file(parse(fixture(true), &config, &tokenizer).unwrap()).unwrap();
        assert_eq!(model.complete("x", "", 3, &|| false).unwrap(), "xxx");
        config["num_experts_per_tok"] = json!(3);
        assert!(
            crate::Model::from_file(parse(fixture(true), &config, &tokenizer).unwrap()).is_err()
        );
    }
    #[test]
    fn bounded_header_mutations() {
        let seed = fixture(false);
        for index in (0..seed.len()).step_by(13) {
            let mut changed = seed.clone();
            changed[index] ^= 0xff;
            super::probe(&changed);
            super::probe(&seed[..index]);
        }
    }
    #[test]
    fn reject_malformed_checkpoints() {
        let (config, tokenizer) = metadata();
        let mut truncated = fixture(false);
        truncated.pop();
        let mut trailing = fixture(false);
        trailing.push(0);
        for bad in [vec![], vec![255; 8], vec![0; 32], truncated, trailing] {
            assert!(parse(bad, &config, &tokenizer).is_err());
        }
        let mut bad = config;
        bad["vocab_size"] = json!(u64::MAX);
        assert!(parse(fixture(false), &bad, &tokenizer).is_err());
    }

    #[test]
    fn tensor_names_are_unique_before_json_object_conversion() {
        let header = r#"{"w":{},"\u0077":{}}"#;
        assert!(serde_json::from_str::<TensorMap>(header).is_err());
        for index in [
            r#"{"weight_map":{"x":"a.safetensors","x":"b.safetensors"}}"#,
            r#"{"weight_map":{},"weight_map":{"w":"a.safetensors"}}"#,
        ] {
            assert!(serde_json::from_str::<WeightIndex>(index).is_err());
        }
    }

    fn split_checkpoint(dir: &Path, moe: bool) -> Value {
        let (mut config, tokenizer) = metadata();
        if moe {
            config["model_type"] = json!("qwen2_moe");
            config["num_experts"] = json!(2);
            config["num_experts_per_tok"] = json!(1);
            config["moe_intermediate_size"] = json!(4);
            config["shared_expert_intermediate_size"] = json!(4);
        }
        std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
        std::fs::write(dir.join("tokenizer.json"), tokenizer.to_string()).unwrap();

        write_shards(dir, &fixture(moe))
    }

    fn write_shards(dir: &Path, bytes: &[u8]) -> Value {
        let size = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let (header, data) = bytes[8..].split_at(size);
        let entries: serde_json::Map<String, Value> = serde_json::from_slice(header).unwrap();
        let mut index = json!({"metadata":{"total_size":data.len()}, "weight_map":{}});
        for part in 0..2 {
            let name = format!("model-{:05}-of-00002.safetensors", part + 1);
            let mut tensors = json!({});
            let mut payload = Vec::new();
            for (key, descriptor) in entries.iter().skip(part).step_by(2) {
                let offsets = &descriptor["data_offsets"];
                let start = offsets[0].as_u64().unwrap() as usize;
                let end = offsets[1].as_u64().unwrap() as usize;
                let base = payload.len();
                payload.extend_from_slice(&data[start..end]);
                tensors[key] = descriptor.clone();
                tensors[key]["data_offsets"] = json!([base, payload.len()]);
                index["weight_map"][key] = json!(name);
            }
            let mut header = serde_json::to_vec(&tensors).unwrap();
            header.resize(header.len().next_multiple_of(8), b' ');
            let mut shard = (header.len() as u64).to_le_bytes().to_vec();
            shard.extend(header);
            shard.extend(payload);
            std::fs::write(dir.join(name), shard).unwrap();
        }
        index
    }

    #[test]
    fn nonzero_paged_experts_match_resident_logits_after_short_retries() {
        use std::cell::Cell;
        let (mut config, tokenizer) = metadata();
        config["model_type"] = json!("qwen2_moe");
        config["num_experts"] = json!(2);
        config["moe_intermediate_size"] = json!(4);
        config["shared_expert_intermediate_size"] = json!(4);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tsugu-sparse-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut bytes = fixture(true);
        let base = 8 + u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        for (i, word) in bytes[base..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let weight = (i * 13 % 31) as f32 / 16.0 - 0.9375;
            word.copy_from_slice(&weight.to_le_bytes()[2..]);
        }
        let index = write_shards(&dir, &bytes);
        let path = dir.join("model.safetensors.index.json");
        std::fs::write(&path, index.to_string()).unwrap();
        std::fs::write(dir.join("tokenizer.json"), tokenizer.to_string()).unwrap();
        let ids = [120, 121, 32, 123];
        let mut results = Vec::new();
        for (k, normalize) in [(1, false), (1, true), (2, false)] {
            config["num_experts_per_tok"] = json!(k);
            config["norm_topk_prob"] = json!(normalize);
            std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
            // Keep the reference unprepared even when the test process
            // requests Apple acceleration or a nonzero preparation budget.
            let mut file = parse(bytes.clone(), &config, &tokenizer).unwrap();
            let mut decoder = crate::Decoder::new(&mut file, 256).unwrap();
            let mut cache = crate::Cache::default();
            let expected = decoder.batch(&ids, &mut cache, true, &|| false).unwrap();
            let next = decoder.step(40, &mut cache, true, &|| false).unwrap();
            // The tied 256 x 4 head narrowly misses the first budget.
            // Only attention (48), experts (144), and routers (12) fit.
            assert_eq!(decoder.prepare(4095, true), (48 + 144 + 12) * 4);
            assert_eq!(decoder.prepare(4096, true), 4096);
            assert_eq!(decoder.prepare(usize::MAX, true), 0);
            let mut model = crate::Model::load(&path).unwrap();
            assert_eq!(model.prepared_bytes(), 0);
            assert_eq!(model.decoder.prepare(usize::MAX, true), 0);
            let scope = model.scoped("sparse", "rust");
            assert_eq!(
                scope
                    .prefill(&ids, &mut crate::Cache::default(), &|| false)
                    .unwrap(),
                expected
            );
            let mut done = false;
            for attempt in 1..=24 {
                let polls = Cell::new(0);
                let retry = scope.acquire(ids.to_vec(), &|| {
                    polls.set(polls.get() + 1);
                    polls.get() > 2
                });
                match retry {
                    Err(error) => assert_eq!(error, "cancelled"),
                    Ok(mut lease) => {
                        let entry = lease.entry.as_mut().unwrap();
                        assert!(attempt > 1);
                        assert_eq!(entry.logits, expected);
                        assert_eq!(
                            model
                                .decoder
                                .step(40, &mut entry.cache, true, &|| false)
                                .unwrap(),
                            next
                        );
                        done = true;
                        break;
                    }
                }
            }
            assert!(
                done,
                "sparse decoding did not advance k={k}, normalize={normalize}"
            );
            assert!(!results.contains(&expected));
            results.push(expected);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn indexed_dense_and_moe_decode_and_require_exact_shard_membership() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tsugu-index-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("model.safetensors.index.json");
        let load = |index: &Value| {
            std::fs::write(&path, index.to_string()).unwrap();
            crate::Model::load(&path)
        };
        for moe in [false, true] {
            let index = split_checkpoint(&dir, moe);
            let model = load(&index).unwrap();
            assert_eq!(model.complete("x", "", 3, &|| false).unwrap(), "xxx");
            drop(model);

            let map = index["weight_map"].as_object().unwrap();
            let (first, shard) = map.iter().next().unwrap();
            let (other, second) = map.iter().find(|(_, name)| *name != shard).unwrap();
            let mut swapped = index.clone();
            swapped["weight_map"][first] = second.clone();
            swapped["weight_map"][other] = shard.clone();
            assert!(load(&swapped).is_err());

            let mut omitted = index.clone();
            omitted["weight_map"].as_object_mut().unwrap().remove(first);
            assert!(load(&omitted).is_err());

            let mut extra = index.clone();
            extra["weight_map"]["absent.weight"] = shard.clone();
            assert!(load(&extra).is_err());

            let mut wrong_size = index.clone();
            wrong_size["metadata"]["total_size"] = json!(1);
            assert!(load(&wrong_size).is_err());

            // Rewrite every reference so that a permissive loader would still
            // resolve the real shard, with no duplicate or mismatched names.
            let filename = shard.as_str().unwrap();
            let mut invalid = index.clone();
            for name in invalid["weight_map"].as_object_mut().unwrap().values_mut() {
                if name == shard {
                    *name = json!(format!("./{filename}"));
                }
            }
            assert!(load(&invalid).is_err());
            std::fs::remove_file(dir.join(filename)).unwrap();
            assert!(load(&index).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
