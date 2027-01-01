//! Small, deterministic models for inference and daemon tests.
fn string(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u64).to_le_bytes());
    out.extend(s.as_bytes());
}
pub fn fixture(qwen: bool) -> Vec<u8> {
    let mut meta = vec![];
    let arch = if qwen { "qwen2" } else { "gpt2" };
    for (key, value) in [
        ("general.architecture", arch),
        ("tokenizer.ggml.model", "gpt2"),
    ] {
        string(&mut meta, key);
        meta.extend(8u32.to_le_bytes());
        string(&mut meta, value);
    }
    for (key, n) in [
        ("block_count", 1u32),
        ("embedding_length", 4),
        ("feed_forward_length", 4),
        ("attention.head_count", 2),
        ("attention.head_count_kv", 1),
        ("context_length", 64),
        ("eos_token_id", 0),
    ] {
        let prefix = if key == "eos_token_id" {
            "tokenizer.ggml"
        } else {
            arch
        };
        string(&mut meta, &format!("{prefix}.{key}"));
        meta.extend(4u32.to_le_bytes());
        meta.extend(n.to_le_bytes());
    }
    let mut extra = 255;
    let mut tokens: Vec<_> = (0..256)
        .map(|i| {
            let code = match i {
                33..=126 | 161..=172 | 174..=255 => i,
                _ => {
                    extra += 1;
                    extra
                }
            };
            char::from_u32(code).unwrap().to_string()
        })
        .collect();
    if qwen {
        tokens.extend([
            "<|fim_prefix|>".into(),
            "<|fim_suffix|>".into(),
            "<|fim_middle|>".into(),
        ]);
    }
    for (key, list) in [("tokens", tokens.as_slice()), ("merges", &[][..])] {
        string(&mut meta, &format!("tokenizer.ggml.{key}"));
        meta.extend(9u32.to_le_bytes());
        meta.extend(8u32.to_le_bytes());
        meta.extend((list.len() as u64).to_le_bytes());
        for s in list {
            string(&mut meta, s);
        }
    }
    let mut info = vec![];
    let mut data = vec![];
    let mut count = 0u64;
    let mut tensor = |name: &str, cols: usize, rows: usize| {
        count += 1;
        string(&mut info, name);
        info.extend(2u32.to_le_bytes());
        info.extend((cols as u64).to_le_bytes());
        info.extend((rows as u64).to_le_bytes());
        info.extend(0u32.to_le_bytes());
        info.extend((data.len() as u64).to_le_bytes());
        for i in 0..cols * rows {
            let high = match name {
                "token_embd.weight" => i % 4 == 0,
                "output.weight" => i == 4 * b'x' as usize,
                _ => name.ends_with("norm.weight"),
            };
            data.extend((if high { 1.0f32 } else { 0.0 }).to_le_bytes());
        }
        data.resize(data.len().next_multiple_of(32), 0);
    };
    tensor("token_embd.weight", 4, tokens.len());
    tensor("output.weight", 4, tokens.len());
    if !qwen {
        tensor("position_embd.weight", 4, 64);
    }
    for key in ["output_norm", "blk.0.attn_norm", "blk.0.ffn_norm"] {
        tensor(&format!("{key}.weight"), 4, 1);
        if !qwen {
            tensor(&format!("{key}.bias"), 4, 1);
        }
    }
    let mut ops = vec![("attn_output", 4), ("ffn_up", 4), ("ffn_down", 4)];
    if qwen {
        ops.extend([("attn_q", 4), ("attn_k", 2), ("attn_v", 2), ("ffn_gate", 4)]);
    } else {
        ops.push(("attn_qkv", 12));
    }
    for (op, n) in ops {
        tensor(&format!("blk.0.{op}.weight"), 4, n);
        if !qwen || matches!(op, "attn_q" | "attn_k" | "attn_v") {
            tensor(&format!("blk.0.{op}.bias"), n, 1);
        }
    }
    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(count.to_le_bytes());
    bytes.extend(11u64.to_le_bytes());
    bytes.extend(meta);
    bytes.extend(info);
    bytes.resize(bytes.len().next_multiple_of(32), 0);
    bytes.extend(data);
    bytes
}
