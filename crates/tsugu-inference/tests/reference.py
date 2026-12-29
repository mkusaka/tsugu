"""Independent full-sequence CPU oracle for the public zenz v1/v2 GGUF files.

Run with NumPy and the GGUF Python package. No model or text is downloaded.
"""
import sys

import gguf
import numpy as np

model = gguf.GGUFReader(sys.argv[1])
weights = {
    t.name: gguf.dequantize(t.data, t.tensor_type).astype(np.float32, copy=False)
    for t in model.tensors
}
vocab = model.fields["tokenizer.ggml.tokens"].contents()
heads = model.fields["gpt2.attention.head_count"].contents()
depth = model.fields["gpt2.block_count"].contents()
epsilon = model.fields["gpt2.attention.layer_norm_epsilon"].contents()
literal = [*range(33, 127), *range(161, 173), *range(174, 256)]
extra = [i for i in range(256) if i not in literal]
alphabet = {n: chr(n) for n in literal}
alphabet.update({n: chr(256 + j) for j, n in enumerate(extra)})
byte_lookup = {ch: i for i, ch in alphabet.items()}


ranks = {tuple(pair.split()): i for i, pair in
         enumerate(model.fields["tokenizer.ggml.merges"].contents())}


def encode(text):
    pieces = [alphabet[b] for b in text.encode()]
    while True:
        pairs = zip(pieces, pieces[1:])
        index = min(((ranks[p], i) for i, p in enumerate(pairs) if p in ranks), default=None)
        if index is None:
            return [vocab.index(piece) for piece in pieces]
        i = index[1]
        pieces[i:i+2] = [pieces[i] + pieces[i+1]]


def norm(x, name):
    mean = x.mean(axis=-1, keepdims=True)
    variance = x.var(axis=-1, keepdims=True)
    y = (x - mean) / np.sqrt(variance + epsilon)
    return y * weights[name + ".weight"] + weights[name + ".bias"]


def project(x, name):
    return x @ weights[name + ".weight"].T + weights[name + ".bias"]


def logits(ids):
    n = len(ids)
    x = weights["token_embd.weight"][ids] + weights["position_embd.weight"][:n]
    for i in range(depth):
        key = f"blk.{i}."
        qkv = project(norm(x, key + "attn_norm"), key + "attn_qkv")
        q, k, v = qkv.reshape(n, 3, heads, -1).transpose(1, 2, 0, 3)
        scores = (q @ k.transpose(0, 2, 1)) / np.sqrt(np.float32(q.shape[-1]))
        scores[:, np.triu_indices(n, 1)[0], np.triu_indices(n, 1)[1]] = -np.inf
        p = np.exp(scores - scores.max(axis=-1, keepdims=True))
        values = (p / p.sum(axis=-1, keepdims=True)) @ v
        x = x + project(values.transpose(1, 0, 2).reshape(n, -1), key + "attn_output")
        ff = project(norm(x, key + "ffn_norm"), key + "ffn_up")
        ff = 0.5 * ff * (1 + np.tanh(0.7978845608 * (ff + 0.044715 * ff**3)))
        x = x + project(ff, key + "ffn_down")
    return weights["output.weight"] @ norm(x[-1], "output_norm")


for reading in ["ニホンゴ", "キョウハイイテンキデス", "ヘンカン"]:
    tokens = encode("\uee00" + reading + "\uee01")
    result = bytearray()
    scores = []
    for _ in range(24):
        out = logits(tokens)
        token = int(out.argmax())
        scores.append((token, round(float(out[token]), 6)))
        if token == vocab.index("</s>"):
            break
        result.extend(byte_lookup[ch] for ch in vocab[token])
        tokens.append(token)
    print(reading, result.decode(), scores)
