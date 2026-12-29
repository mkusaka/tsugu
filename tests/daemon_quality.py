"""Measure interactive top-1 quality against the same daemon without a model.

Build tsugud in release mode. Set TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2 as
described in crates/tsugu-inference/README.md. Run python3 tests/daemon_quality.py
from the workspace root. By default both quick policies run. Set
TSUGU_QUICK_RANK=0 or 1 to select just one. Each model also runs in offer
mode. An offer must leave the entire ordered dictionary list intact. The
candidate gain counts only new exact references absent from that list.
This is potential candidate coverage, independent of user selection.

Each fresh process receives 24 sequential synthetic requests after loading.
The p95 is the nearest-rank stdio round trip including JSON and excluding
model load and UI. A matching list can mean timeout, abstention, or agreement.
Exact matches on this small, deliberately balanced fixture measure regression
behavior only. See kana_quality.py for the unrestricted generation comparison.
"""
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

from kana_quality import BIN, MODELS

FIXTURE = Path(__file__).with_name("kana_quality.tsv")
FIXTURE_SHA256 = "8d35790e38364e4bfaf7d4918234faf313117762c7b2f00f73026b36d15f2218"


def verified_model(version):
    key = f"TSUGU_ZENZ_{version}"
    path = os.environ.get(key)
    if not path or not Path(path).is_file():
        raise SystemExit(f"Set {key} to a local zenz fixture")
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    if digest.hexdigest() != MODELS[version]:
        raise SystemExit(f"Incorrect {key} checksum")
    return path


def measure(rows, model=None, quick="0", op="convert"):
    samples, lists = [], []
    offers = [] if op == "offer" else None
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        # Forward only backend controls. Never inherit a personal dictionary,
        # model path, daemon address, or learning profile.
        for key in ("TSUGU_BACKEND", "TSUGU_PREPARE_MIB"):
            if key in os.environ:
                env[key] = os.environ[key]
        env.update(TSUGU_HOME=home, TSUGU_QUICK_RANK=quick,
                   TSUGU_LAZY_MODELS="1", RAYON_NUM_THREADS="4")
        if model:
            env["TSUGU_KANA_MODEL"] = model
        with subprocess.Popen([BIN / "tsugud", "--stdio"], env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def call(op, **fields):
                request = dict(op=op, scope="fixture", language="kana", **fields)
                child.stdin.write(json.dumps(request).encode() + b"\n")
                child.stdin.flush()
                if not select.select([child.stdout], [], [], 5)[0]:
                    raise TimeoutError(f"no daemon response for {op}")
                line = child.stdout.readline()
                if not line:
                    raise RuntimeError(f"daemon exited during {op}")
                return json.loads(line)

            try:
                call("warm")
                deadline = time.monotonic() + 30
                while json.loads(call("status"))["conversion"] != bool(model):
                    if time.monotonic() >= deadline:
                        raise TimeoutError("incorrect model state")
                    time.sleep(.05)
                for row in rows:
                    start = time.perf_counter_ns()
                    answers = json.loads(call(op, prefix=row["context"], value=row["reading"]))
                    samples.append((time.perf_counter_ns() - start) / 1e6)
                    if offers is not None:
                        if not isinstance(answers, list) or len(answers) != 2:
                            raise AssertionError(f"invalid offer reply for {row['id']}")
                        answers, extra = answers
                        offers.append(extra)
                    if (not isinstance(answers, list) or not answers
                            or not all(isinstance(v, str) and v for v in answers)
                            or len(answers) != len(set(answers))):
                        raise AssertionError(f"invalid candidates for {row['id']}")
                    lists.append(answers)
            finally:
                child.terminate()
    return lists, sorted(samples), offers


def report(label, rows, baseline, result, quick=False):
    lists, samples, offers = result
    changed, gained, lost = [], [], []
    offered, added = [], []
    hits = 0
    for i, (row, before, after) in enumerate(zip(rows, baseline, lists)):
        if offers is not None:
            if before != after:
                raise AssertionError(f"offer altered dictionary order for {row['id']}")
            extra = offers[i]
            if extra is not None:
                if not isinstance(extra, str) or not extra.strip() or extra in before:
                    raise AssertionError(f"empty or duplicate offer for {row['id']}")
                offered.append(row["id"])
                if extra == row["expected"]:
                    added.append(row["id"])
        if not set(before).issubset(after) or (quick and len(before) != len(after)):
            raise AssertionError(f"dictionary candidate mismatch for {row['id']}")
        if before != after:
            changed.append(row["id"])
        correct = after[0] == row["expected"]
        hits += correct
        if correct != (before[0] == row["expected"]):
            (gained if correct else lost).append(row["id"])
    n = len(samples)
    coverage = []
    if offers is not None:
        existing = sum(row["expected"] in values for row, values in zip(rows, baseline))
        coverage = [f"offers={len(offered)}/{n}", f"candidate-gain={len(added)}/{n}",
                    f"coverage={existing}->{existing + len(added)}/{n}",
                    "offered-ids=" + (",".join(offered) or "-"),
                    "added-ids=" + (",".join(added) or "-")]
    print(label, f"exact={hits}/{n}", f"p95={samples[math.ceil(.95 * n) - 1]:.3f}ms",
          f"over50ms={sum(t > 50 for t in samples)}/{n}", f"changed={len(changed)}/{n}",
          "ids=" + (",".join(changed) or "-"), "gained=" + (",".join(gained) or "-"),
          "lost=" + (",".join(lost) or "-"), *coverage, flush=True)


def main():
    text = FIXTURE.read_text(encoding="utf-8")
    if hashlib.sha256(text.encode()).hexdigest() != FIXTURE_SHA256:
        raise SystemExit("unrecognized kana quality fixture")
    rows = list(csv.DictReader(text.splitlines(), delimiter="\t"))
    choice = os.environ.get("TSUGU_QUICK_RANK")
    if choice not in (None, "0", "1"):
        raise SystemExit("TSUGU_QUICK_RANK must be 0 or 1")
    baseline = measure(rows)
    report("dictionary", rows, baseline[0], baseline)
    for version in MODELS:
        path = verified_model(version)
        for quick in (choice,) if choice else ("0", "1"):
            report(f"{version} quick={quick}", rows, baseline[0],
                   measure(rows, path, quick), quick == "1")
        report(f"{version} offer", rows, baseline[0], measure(rows, path, op="offer"))


if __name__ == "__main__":
    main()
