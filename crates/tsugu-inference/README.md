# Local inference

This crate reads a user-selected little-endian GGUF v2/v3 file. It performs
no network access and does not bundle model weights. GPT-2 uses learned
positions, layer normalization, packed QKV and GELU. Qwen2 uses grouped-query
attention, RoPE, RMS normalization and SwiGLU. The matrix reader supports
F32, F16, BF16, Q8_0, Q5_0 and Q4_K through Q6_K. Unsupported layouts fail
before evaluation. Use trusted files and verify their checksums.

## Reproducibility

The following are the exact test artifacts. Their licenses are independent of
the source repository license. Both zenz models are by Keita Miwa under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
The Qwen artifact is from the [Qwen team](https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF).

| Variable | Model file | SHA-256 |
| --- | --- | --- |
| TSUGU_ZENZ_V1 | [zenz-v1 Q8_0](https://huggingface.co/Miwa-Keita/zenz-v1/blob/b818595733d1d0e74ec79df9422182835a18ba6e/ggml-model-Q8_0.gguf) | `e11c68203e20bd28e155b9d8751def7e3a52bcee079e52df1145f5ce5265fd14` |
| TSUGU_ZENZ_V2 | [zenz-v2 Q5_K_M](https://huggingface.co/Miwa-Keita/zenz-v2-gguf/blob/a4b653da54904aa8a5dfbf9e7428b1f0c6b2e50e/zenz-v2-Q5_K_M.gguf) | `22b8d8190bba8c9fec075ffb5b323b0f0d65c7c5f5ff82011799a0c3049d9662` |
| TSUGU_MODEL | [Qwen2.5-Coder-0.5B-Instruct Q4_K_M](https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/main/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf) | `1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32` |

Set the variables above locally. Run from the workspace root. The independent
Python oracle uses NumPy 2.3.5 and gguf 0.19.0 for validation only.

```sh
cargo +ohm test -p tsugu-inference
cargo +ohm test -p tsugu-inference --release --lib -- --ignored --nocapture --test-threads=1
python crates/tsugu-inference/tests/reference.py "$TSUGU_ZENZ_V1"
python crates/tsugu-inference/tests/reference.py "$TSUGU_ZENZ_V2"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-inference --release --example zenz -- "$TSUGU_ZENZ_V2"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-inference --release --example prefix -- "$TSUGU_MODEL"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-completion --release --example fim -- "$TSUGU_MODEL"
```

The ordinary test suite synthesizes miniature GGUF files in memory and
checks both architectures, cancellation, stream boundaries, cache isolation,
ranking, malformed inputs and concurrent requests. Only the two explicitly
ignored tests need the external zenz files.

## Reference comparison

The Python implementation evaluates the full causal sequence afresh at
every step. Rust decodes a prompt in tiles of up to 32 tokens and then uses
per-layer cached keys and values. Greedy generation on both tested zenz
artifacts produced the following outputs in both implementations.

| Reading | Output |
| --- | --- |
| にほんご | 日本語 |
| きょうはいいてんきです | 今日はいい天気です |
| へんかん | 変換 |

For the first row the four argmax token IDs including EOS were 304, 358, 698
and 3. Across these four logits the largest observed absolute differences
were approximately 0.000006 for v1 and 0.000017 for v2. The test tolerates
0.001. Both artifacts declare token 2 as EOS, but produce token 3 followed
by padding. The tokenizer recognizes the specific vocabulary signature
and uses the trained end marker. The v2 scoring path optionally conditions
on 192 UTF-8 bytes of preceding text, converts readings to katakana, and
scores dictionary alternatives by summed log probability including EOS.

The Qwen FIM example initially generated the expected expression followed
by a repeated closing brace and a partial second function. The streaming
path now buffers possible suffix overlaps across token boundaries, up to
96 UTF-8 bytes, and suppresses special tokens. The resulting addition
function contained `a + b` and compiled to Rust metadata. This is one
fixture and does not establish general code quality or tokenizer parity.

## Cache and cancellation

Unscoped requests keep no inference state between calls. The explicit
`model.scoped(scope, language)` interface reuses one prompt per model only
when both nonempty keys match. Choose a document-specific scope where
cross-document reuse is undesirable. Exact prompts reuse final logits.
Edits rewind every layer to the common token prefix and recompute the
changed tail. Generated positions are excluded on return, including
cancellation between layers. Concurrent requests never share mutable
tensors. Only the newest request may restore its prompt, and `clear()`
invalidates outstanding leases. No mutex is held across user callbacks.

The model accepts at most 8 GiB of input. The active context is bounded by
the architecture, 8,192 tokens and 256 MiB of logical KV data per call.
Retained KV vector capacity is capped at 64 MiB, plus IDs, logits and
scratch space. Allocation overhead and concurrent calls can increase RSS.
Cached state remains in process memory until replacement, explicit clearing
or model drop. Dropping vectors does not securely overwrite memory. Avoid
submitting sensitive fields. A cancellation error leaves the caller's
already streamed complete fragments available, while unconfirmed suffix
overlap and incomplete UTF-8 stay private to the cancelled call.

## CPU performance observations

A shared Linux x86-64 VM with AMD EPYC 9V74, ohm-rust 1.100.0-18, release
optimization and mold produced the following exploratory measurements.
The scalar zenz-v2 implementation took 836 ms for the first conversion of
the four-kana reading above. Tiling the prompt, decoding each quantized
row once per tile, exposing independent accumulators to LLVM and using
four Rayon workers yielded 250 ms for the first and 263 ms for a repeated
conversion without prompt reuse. Concurrent build load inflated another
run above one second. These individual observations are neither percentiles
nor Apple Silicon measurements. The 50 ms conversion target remains open.

With the Qwen fixture, four workers took 1.204 s to the first token and
2.629 s to the completed expression with suffix detection. Model loading
was excluded. An application with a shorter deadline should fall back to
local history or dictionary candidates.

The CPU path does not implement Metal, Accelerate, MoE or Safetensors.
Further work includes model-specific pretokenization parity outside the
fixtures, profiling on the target Mac and larger held-out quality sets.
