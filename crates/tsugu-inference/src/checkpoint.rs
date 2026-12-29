//! Single-file Hugging Face Qwen2 checkpoints. Never execute model-provided code.
use crate::{gguf::File, Result};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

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

pub(crate) fn load(path: &Path, bytes: Vec<u8>) -> Result<File> {
    let config = sidecar(&path.with_file_name("config.json"), 1 << 20)?;
    let tokenizer = sidecar(&path.with_file_name("tokenizer.json"), 32 << 20)?;
    parse(bytes, &config, &tokenizer)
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

fn parse(bytes: Vec<u8>, config: &Value, tokenizer: &Value) -> Result<File> {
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

    let len = u64::from_le_bytes(bytes.get(..8).ok_or("missing header")?.try_into().unwrap());
    if len > 16 << 20 || len == 0 {
        return Err("invalid header length".into());
    }
    let base = 8 + len as usize;
    let header: Value = serde_json::from_slice(bytes.get(8..base).ok_or("truncated header")?)
        .map_err(|_| "bad tensor metadata")?;
    let tensors = header.as_object().ok_or("invalid header object")?;
    if tensors.len() > 32768 {
        return Err("too many tensors".into());
    }
    let data = Arc::new(bytes);
    let mut ranges = Vec::new();
    for (key, tensor) in tensors {
        if key == "__metadata__" {
            continue;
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
        if end.checked_sub(start) != Some(size) || end > (data.len() - base) as u64 {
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
    ranges.sort_unstable();
    let mut cursor = 0;
    for (begin, end) in ranges {
        if begin != cursor {
            return Err("gap or overlapping data".into());
        }
        cursor = end;
    }
    if cursor != (data.len() - base) as u64 {
        return Err("trailing tensor data".into());
    }
    if config["tie_word_embeddings"] != true && !file.has("output.weight") {
        return Err("missing independent output head".into());
    }
    Ok(file)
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
    #[test]
    fn safe_tensor_to_greedy_decode() {
        let (config, tokenizer) = metadata();
        let model =
            crate::Model::from_file(parse(fixture(false), &config, &tokenizer).unwrap()).unwrap();
        assert_eq!(model.complete("x", "", 3, &|| false).unwrap(), "xxx");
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
}
