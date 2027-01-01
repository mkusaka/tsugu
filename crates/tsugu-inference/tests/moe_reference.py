"""Independent float64 oracle for the pinned Palace-9 checkpoint."""

import hashlib
import json
from pathlib import Path
import sys

import numpy as np


def checked(name, digest):
    data = (directory / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"unexpected Palace-9 file {name}")
    return data


directory = Path(sys.argv[1])
raw = checked("model.safetensors", "bcbe64f650c13ebb3a3a22af328f98cb362e9f3862a4e9513853e410f1ac13b7")
config = json.loads(checked("config.json", "f5e28c83516ea948794032bf9faaf3e6de3294462ebc4ea735b710539b356565"))
tokenizer = json.loads(checked("tokenizer.json", "aa8b611aa16ca8bacf4421291a96e3d357853bb61727cdba6ec5b88f5bfb508d"))
base = 8 + int.from_bytes(raw[:8], "little")
weights = {}
for key, tensor in json.loads(raw[8:base]).items():
    if key == "__metadata__":
        continue
    if tensor["dtype"] != "F32":
        raise ValueError(key)
    start, end = tensor["data_offsets"]
    values = np.frombuffer(raw[base + start : base + end], "<f4")
    weights[key] = values.reshape(tensor["shape"]).astype(np.float64)

layer = "model.layers.0."


def norm(x, key):
    return weights[key + ".weight"] * x / np.sqrt(
        np.mean(x * x, axis=-1, keepdims=True) + config["rms_norm_eps"]
    )


def project(x, name):
    return x @ weights[layer + name + ".weight"].T + weights.get(layer + name + ".bias", 0)


def rotate(x):
    half = x.shape[-1] // 2
    angle = np.arange(x.shape[1])[:, None] / config["rope_theta"] ** (np.arange(half) / half)
    left, right = np.split(x, 2, axis=-1)
    return np.concatenate(
        (left * np.cos(angle) - right * np.sin(angle),
         right * np.cos(angle) + left * np.sin(angle)),
        axis=-1,
    )


def softmax(x):
    y = np.exp(x - x.max(axis=-1, keepdims=True))
    return y / y.sum(axis=-1, keepdims=True)


def expert(x, key):
    gate = project(x, key + ".gate_proj")
    return project(project(x, key + ".up_proj") * gate / (1 + np.exp(-gate)), key + ".down_proj")


def forward(history):
    ids = [config["bos_token_id"]] + [tokenizer["model"]["vocab"][c] for c in history]
    x = weights["model.embed_tokens.weight"][ids]
    a = norm(x, layer + "input_layernorm")

    def heads(name):
        values = project(a, "self_attn." + name + "_proj")
        return values.reshape(len(ids), -1, 4).transpose(1, 0, 2)

    # Only the final query contributes to the next distribution in this one-layer model.
    q = rotate(heads("q"))[:, -1:, :]
    k = np.repeat(rotate(heads("k")), 3, axis=0)
    v = np.repeat(heads("v"), 3, axis=0)
    attention = softmax(q @ k.transpose(0, 2, 1) / 2) @ v
    x = x[-1] + project(attention.ravel(), "self_attn.o_proj")
    a = norm(x, layer + "post_attention_layernorm")
    p = softmax(project(a, "mlp.gate"))
    # Palace-9 keeps the original probabilities after top-two selection.
    shared = expert(a, "mlp.shared_expert") / (1 + np.exp(-project(a, "mlp.shared_expert_gate")))
    x += shared + sum(p[i] * expert(a, f"mlp.experts.{i}") for i in np.argsort(p)[-2:])
    logits = weights["lm_head.weight"] @ norm(x, "model.norm")
    return history, ids, logits.tolist()


histories = ["", *"abcdefghi", "aa", "j", "ae", "aeb", "adbe", "aebfc", "adbecf", "aebficgd"]
print(json.dumps([forward(h) for h in histories], allow_nan=False))
