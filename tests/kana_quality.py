"""Offline top-1 comparison on fixed synthetic examples. Run from the repository root.

    cargo +ohm build --offline --locked --release -p tsugu-inference --example quality -p tsugu-completion --bin tsugu
    RAYON_NUM_THREADS=4 python3 tests/kana_quality.py

For the separate offer diagnostic, also build the release tsugud binary and run
RAYON_NUM_THREADS=4 python3 tests/kana_quality.py --offers. This reports only
aggregates over the original 24 rows. Every offered token including EOS must
reach 95% confidence and the generated text must pass the model's safety
checks. New means absent from the model-free daemon's eight dictionary
candidates. Coverage measures whether a reference can be selected, without
changing top-1 order. This does not simulate the interactive deadline.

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
import argparse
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


def generate(version, rows, *, offers=False):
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
    command = [BIN / "examples" / "quality", path]
    if offers:
        command.append("--offers")
    raw = subprocess.check_output(command, input=requests.encode(), timeout=300)
    results = [json.loads(line) for line in raw.splitlines()]
    if len(results) != len(rows) or not all(
            (offers and value is None) or isinstance(value, str) for value in results):
        raise ValueError("incomplete model output")
    return results


def dictionary(rows):
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, TSUGU_HOME=home)
        return [subprocess.check_output([BIN / "tsugu", "ime"], env=env,
                                        input=(row["reading"] + " \n").encode(),
                                        timeout=5).decode() for row in rows]


def offer_report(rows, gate=False):
    # Ask only the model-free daemon for ordered candidates. The offline
    # example is the sole source of offers and never sees the references.
    requests = "".join(json.dumps(dict(op="convert", scope="fixture", language="kana",
                                       value=row["reading"])) + "\n" for row in rows)
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env["TSUGU_HOME"] = home
        raw = subprocess.check_output([BIN / "tsugud", "--stdio"], env=env,
                                      input=requests.encode(), timeout=30)
    lists = [json.loads(json.loads(line)) for line in raw.splitlines()]
    if len(lists) != len(rows) or not all(isinstance(v, list) and 1 <= len(v) <= 8
                                          and all(isinstance(s, str) for s in v) for v in lists):
        raise ValueError("invalid dictionary results")
    total = len(rows)
    baseline = sum(row["expected"] in words for row, words in zip(rows, lists))
    for version in MODELS:
        offers = generate(version, rows, offers=True)
        offered = exact = new = gained = 0
        for row, words, value in zip(rows, lists, offers):
            if value is None:
                continue
            if not value.strip():
                raise ValueError("empty offer")
            offered += 1
            correct = value == row["expected"]
            exact += correct
            if value not in words:
                new += 1
                gained += correct
        print(version, f"offers={offered}/{total}", f"abstained={total-offered}/{total}",
              f"exact-offers={exact}", f"new={new}", f"candidate-gain={gained}",
              f"coverage={baseline}->{baseline+gained}/{total}", flush=True)


        if gate and (offered != exact or baseline + gained < {"V1": 19, "V2": 18}[version]):
            raise AssertionError(f"{version} offer precision or coverage regressed")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--offers", action="store_true",
                        help="measure no-deadline offer coverage instead of greedy top-1")
    parser.add_argument("--gate", action="store_true",
                        help="enforce accuracy floors for the pinned synthetic fixture")
    args = parser.parse_args()
    if args.gate:
        digest = hashlib.sha256(Path(__file__).with_suffix(".tsv").read_bytes()).hexdigest()
        if digest != "8d35790e38364e4bfaf7d4918234faf313117762c7b2f00f73026b36d15f2218":
            raise ValueError("unexpected fixture for quality gate")
    with Path(__file__).with_suffix(".tsv").open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    if len(rows) != 24 or len({r["id"] for r in rows}) != 24:
        raise ValueError("expected 24 unique fixture IDs")
    if args.offers:
        offer_report(rows, args.gate)
        return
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
        if args.gate and sum(hits) < {"dictionary": 11, "V1": 19, "V2": 21}[name]:
            raise AssertionError(f"{name} top-1 accuracy regressed")


if __name__ == "__main__":
    main()
