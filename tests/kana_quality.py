"""Offline top-1 comparison on fixed synthetic examples. Run from the repository root.

    cargo +ohm build --offline --locked --release -p tsugu-inference --example quality -p tsugu-completion --bin tsugu
    RAYON_NUM_THREADS=4 python3 tests/kana_quality.py

Use TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2 from crates/tsugu-inference/README.md.
Rows were fixed before generation, separate from project smoke and golden tests.
This does not establish exclusion from external model training. Composition
uses the bundled sample vocabulary. Vocabulary deliberately covers missing
entries. Context pairs test the same reading with different left contexts.
The model API receives left context. V1 ignores it and V2 uses it. A second
pass with empty context on those eight rows measures context sensitivity.
Echoes count exact copies of the entire nonempty context in place of the answer.

The baseline uses the sample dictionary in a fresh profile. Model outputs
are greedy generations capped at 24 tokens, without the daemon's deadline,
fallback, candidate reranking or learning.
A single exact reference penalizes valid alternate spellings. The small,
balanced sample is diagnostic and cannot estimate daily conversion quality.
"""
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

BIN = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release"
MODELS = {
    "V1": "e11c68203e20bd28e155b9d8751def7e3a52bcee079e52df1145f5ce5265fd14",
    "V2": "22b8d8190bba8c9fec075ffb5b323b0f0d65c7c5f5ff82011799a0c3049d9662",
}


def generate(version, rows):
    key = f"TSUGU_ZENZ_{version}"
    path = os.environ.get(key)
    if not path or not Path(path).is_file():
        raise SystemExit(f"Set {key} to a local GGUF fixture")
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    if digest.hexdigest() != MODELS[version]:
        raise SystemExit(f"Unexpected {key} fixture checksum")
    requests = "".join(json.dumps([row["context"], row["reading"]]) + "\n" for row in rows)
    raw = subprocess.check_output([BIN / "examples" / "quality", path],
                                  input=requests.encode(), timeout=300)
    results = [json.loads(line) for line in raw.splitlines()]
    if len(results) != len(rows) or not all(isinstance(value, str) for value in results):
        raise ValueError("incomplete model output")
    return results


def dictionary(rows):
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, TSUGU_HOME=home)
        return [subprocess.check_output([BIN / "tsugu", "ime"], env=env,
                                        input=(row["reading"] + " \n").encode(),
                                        timeout=5).decode() for row in rows]


def main():
    with Path(__file__).with_suffix(".tsv").open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    if len(rows) != 24 or len({r["id"] for r in rows}) != 24:
        raise ValueError("expected 24 unique fixture IDs")
    outputs = {"dictionary": dictionary(rows)}
    ablation = [dict(row, context="") for row in rows if row["context"]]
    if len(ablation) != 8:
        raise ValueError("expected eight nonempty contexts")
    no_context = {}
    for version in MODELS:
        generated = generate(version, rows + ablation)
        outputs[version] = generated[:len(rows)]
        no_context[version] = sum(answer == row["expected"]
                                  for answer, row in zip(generated[len(rows):], ablation))
    for name, answers in outputs.items():
        hits = [answer == row["expected"] for row, answer in zip(rows, answers)]
        counts = []
        for group in ("composition", "vocabulary", "context"):
            subset = [hit for hit, row in zip(hits, rows) if row["group"] == group]
            if len(subset) != 8:
                raise ValueError(f"unexpected {group} size")
            counts.append(f"{group}={sum(subset)}/{len(subset)}")
        if name in no_context:
            echoes = sum(bool(row["context"]) and answer == row["context"]
                         for row, answer in zip(rows, answers))
            counts.extend([f"ablated={no_context[name]}/8", f"echoes={echoes}/8"])
        misses = [row["id"] for row, hit in zip(rows, hits) if not hit]
        print(name, *counts, f"exact={sum(hits)}/{len(hits)}", "misses=" + ",".join(misses))


if __name__ == "__main__":
    main()
