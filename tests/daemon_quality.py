"""Measure interactive top-1 quality against the same daemon without a model.

Build tsugud in release mode. Set TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2 as
described in crates/tsugu-inference/README.md. Run python3 tests/daemon_quality.py
from the workspace root. By default both quick policies run. Set
TSUGU_QUICK_RANK=0 or 1 to select just one. Each model also runs in offer
mode. An offer must leave the entire ordered dictionary list intact. The
candidate gain counts only new exact references absent from that list.
This is potential candidate coverage, independent of user selection.

Use --async-offers to compare only the dictionary and the 500 ms background
offer policy. The measured round trip includes transport overhead beyond the
worker budget. An untimed socket probe checks recovery after abandoning a
request. It cannot prove the precise time at which inference stopped.

Use --after-offer to run one 500 ms offer_async before each normal 40 ms
conversion in the same scope. The foreground time excludes the preceding
offer. Worker replies inside 40 ms are counted separately from fallbacks.

Add --replay-ime after building the tsugu-completion rank_replay example
in release mode. It applies each returned order to a fresh standard
session, then commits with Enter. This isolates the user-visible effect
of reordering existing candidates. For an offer, it also checks that the
new entry can be selected without changing the default. For each reachable
reference, replay the shorter Up or Down path and confirm with Enter.
ime-within-one includes defaults and one-arrow selections. IMK delivery and
timing are excluded.

Each fresh process receives 24 sequential synthetic readings after loading.
The p95 is the nearest-rank stdio round trip including JSON and excluding
model load and UI. A matching list can mean timeout, abstention, or agreement.
The worker-return count includes abstentions and unchanged results. Fallback
includes an unavailable model, a busy queue, failure or a missed deadline.
A fixed singleton in quick conversion needs no worker call.
Count the first request separately from identical async retries. Retry-only
gains are exact new candidates first seen on the second call.
Exact matches on this small, deliberately balanced fixture measure regression
behavior only. See kana_quality.py for the unrestricted generation comparison.
"""
import argparse
import csv
import hashlib
import functools
import json
import math
import os
from pathlib import Path
import select
import socket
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


def warm_model(call, model):
    call("warm")
    deadline = time.monotonic() + 30
    while json.loads(call("status"))["conversion"] != bool(model):
        if time.monotonic() >= deadline:
            raise TimeoutError("incorrect model state")
        time.sleep(.05)


def probe_disconnect(env):
    if os.environ.get("TSUGU_STDIO") == "1":
        print("Socket disconnect check skipped in stdio-only mode", flush=True)
        return
    path = Path(env["TSUGU_HOME"]) / "tsugu.sock"

    def send(peer, op, **fields):
        peer.settimeout(5)
        peer.connect(str(path))
        request = dict(op=op, scope="fixture", language="kana", **fields)
        peer.sendall(json.dumps(request).encode() + b"\n")

    def call(op, **fields):
        with socket.socket(socket.AF_UNIX) as peer:
            send(peer, op, **fields)
            with peer.makefile("rb") as stream:
                return json.loads(stream.readline(65536))

    with subprocess.Popen([BIN / "tsugud"], env=env) as child:
        try:
            deadline = time.monotonic() + 5
            while not path.is_socket():
                if child.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("socket daemon did not start")
                time.sleep(.01)
            warm_model(call, True)
            call("learn", prefix="にほん", value="二本")
            with socket.socket(socket.AF_UNIX) as peer:
                send(peer, "offer_async", value="こうしんりれき" * 4)
                pending = not select.select([peer], [], [], .01)[0]
            # Check a distinct request immediately, then again after the
            # abandoned worker's budget. No late extra may leak into either.
            for delay in (0, .55):
                time.sleep(delay)
                answer = json.loads(call("offer_async", value="にほん"))
                if answer != [["二本", "日本", "にほん"], None]:
                    raise AssertionError("unexpected offer after disconnect")
            print(f"pending-at-disconnect={pending} recovery=passed", flush=True)
        finally:
            child.terminate()


def measure(rows, model=None, quick="0", op="convert", *, stdio_only=False, offer_baseline=None):
    background = []
    samples, lists, retries, outcomes = [], [], [], []
    retry_gains = []
    offers = [] if op in ("offer", "offer_async") else None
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
        with subprocess.Popen([BIN / "tsugud", "--stdio", "--rank-outcomes"], env=env,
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
                outcome, response = json.loads(line)
                if op in ("convert", "offer", "offer_async"):
                    if outcome not in ("returned", "fallback", "fixed"):
                        raise AssertionError("unexpected outcome in a fresh profile")
                    outcomes.append(outcome)
                return response

            try:
                warm_model(call, model)
                for index, row in enumerate(rows):
                    if offer_baseline is not None:
                        # Only the next foreground call belongs to the main samples.
                        start = time.perf_counter_ns()
                        prior = json.loads(call("offer_async", prefix=row["context"], value=row["reading"]))
                        elapsed = (time.perf_counter_ns() - start) / 1e6
                        status = outcomes.pop()
                        if (not isinstance(prior, list) or len(prior) != 2
                                or prior[0] != offer_baseline[index] or status == "fixed"):
                            raise AssertionError(f"invalid prior offer for {row['id']}")
                        extra = prior[1]
                        if extra is not None and (status != "returned" or not isinstance(extra, str)
                                                  or not extra.strip() or extra in prior[0]):
                            raise AssertionError(f"invalid prior candidate for {row['id']}")
                        background.append((elapsed, status, extra))
                    start = time.perf_counter_ns()
                    answers = json.loads(call(op, prefix=row["context"], value=row["reading"]))
                    samples.append((time.perf_counter_ns() - start) / 1e6)
                    if offers is not None and (not isinstance(answers, list) or len(answers) != 2):
                        raise AssertionError(f"invalid offer reply for {row['id']}")
                    if op == "offer_async":
                        # Retry even after a deadline miss. A later candidate
                        # must not inflate the first request's coverage.
                        start = time.perf_counter_ns()
                        retry = json.loads(call(op, prefix=row["context"], value=row["reading"]))
                        retries.append((time.perf_counter_ns() - start) / 1e6)
                        if (not isinstance(retry, list) or len(retry) != 2
                                or retry[0] != answers[0]
                                or (answers[1] is not None and retry[1] != answers[1])):
                            raise AssertionError(f"inconsistent second offer for {row['id']}")
                        extra = retry[1]
                        if extra is not None:
                            if (outcomes[-1] != "returned" or not isinstance(extra, str)
                                    or not extra.strip() or extra in retry[0]):
                                raise AssertionError(f"invalid retry offer for {row['id']}")
                            if answers[1] is None and extra == row["expected"]:
                                retry_gains.append(row["id"])
                    if offers is not None:
                        answers, extra = answers
                        offers.append(extra)
                    if (not isinstance(answers, list) or not answers
                            or not all(isinstance(v, str) and v for v in answers)
                            or len(answers) != len(set(answers))):
                        raise AssertionError(f"invalid candidates for {row['id']}")
                    lists.append(answers)
            finally:
                child.terminate()
        if op == "offer_async":
            p95 = sorted(retries)[math.ceil(.95 * len(retries)) - 1]
            print(f"Immediate same-scope offer retry n={len(retries)} p95={p95:.3f}ms "
                  f"over50ms={sum(t > 50 for t in retries)} "
                  f"worker-returned={outcomes[1::2].count('returned')}/{len(retries)} "
                  f"retry-only-gain={len(retry_gains)}/{len(retries)} "
                  "retry-only-ids=" + (",".join(retry_gains) or "-"), flush=True)
            if stdio_only:
                print("Skipped Unix socket disconnect recovery (--stdio-only)")
            else:
                probe_disconnect(env)
    first = outcomes[::2] if retries else outcomes
    if len(first) != len(rows) or (not model and "returned" in outcomes):
        raise AssertionError("inconsistent ranking accounting")
    if offer_baseline is not None:
        if len(background) != len(rows):
            raise AssertionError("missing prior offer")
        n = len(rows)
        p95 = sorted(t for t, _, _ in background)[math.ceil(.95 * n) - 1]
        hits = [row["id"] for row, t, status in zip(rows, samples, first)
                if t <= 40 and status == "returned"]
        for row, (_, _, extra), status, after in zip(rows, background, first, lists):
            if status == "returned" and extra is not None and extra not in after:
                raise AssertionError(f"converted list lost prior candidate for {row['id']}")
        print(f"Prior offer_async p95={p95:.3f}ms "
              f"worker-returned={sum(s == 'returned' for _, s, _ in background)}/{n} "
              f"extras={sum(v is not None for _, _, v in background)}/{n} "
              f"foreground-worker-within40ms={len(hits)}/{n} "
              "foreground-ids=" + (",".join(hits) or "-"), flush=True)
    return lists, samples, offers, first


def replay_ime(rows, orders, offers):
    payload = b"".join(
        json.dumps([row["reading"], row["expected"],
                    order if offers is None else None,
                    None if offers is None else offers[i]]).encode() + b"\n"
        for i, (row, order) in enumerate(zip(rows, orders)))
    replay = subprocess.run([BIN / "examples" / "rank_replay"], input=payload,
                            capture_output=True, check=True, timeout=15)
    count, exact, available, changed, within_one = json.loads(replay.stdout)
    if count != len(rows) or not 0 <= exact <= within_one <= available <= count or not 0 <= changed <= count:
        raise AssertionError("invalid Space replay totals")
    return [f"ime-enter-exact={exact}/{count}", f"ime-available={available}/{count}",
            f"ime-within-one={within_one}/{count}", f"ime-first-changed={changed}/{count}"]


def report(label, rows, baseline, result, quick=False, budget=50, *, ime=False):
    lists, samples, offers, first = result
    if not rows or any(len(values) != len(rows) for values in (baseline, lists, samples, first)):
        raise AssertionError("incomplete conversion trial")
    if offers is not None and len(offers) != len(rows):
        raise AssertionError("incomplete offer trial")
    changed, gained, lost = [], [], []
    offered, added = [], []
    hits = 0
    for i, (row, before, after) in enumerate(zip(rows, baseline, lists)):
        if offers is not None:
            if before != after:
                raise AssertionError(f"offer altered dictionary order for {row['id']}")
            extra = offers[i]
            if extra is not None:
                if (first[i] != "returned" or not isinstance(extra, str)
                        or not extra.strip() or extra in before):
                    raise AssertionError(f"empty or duplicate offer for {row['id']}")
                offered.append(row["id"])
                if extra == row["expected"]:
                    added.append(row["id"])
        if (first[i] == "fixed") != (quick and len(before) == 1):
            raise AssertionError(f"unexpected fixed order for {row['id']}")
        if not set(before).issubset(after) or (quick and len(before) != len(after)):
            raise AssertionError(f"dictionary candidate mismatch for {row['id']}")
        if before != after:
            if first[i] != "returned":
                raise AssertionError(f"non-worker response altered dictionary order for {row['id']}")
            changed.append(row["id"])
        correct = after[0] == row["expected"]
        hits += correct
        if correct != (before[0] == row["expected"]):
            (gained if correct else lost).append(row["id"])
    n = len(samples)
    # Keep the original sample/outcome pairs until after grouping. A fast
    # fallback is not a measurement of a successful neural operation.
    timings = []
    for outcome in ("returned", "fixed", "fallback"):
        times = sorted(t for t, status in zip(samples, first) if status == outcome)
        if times:
            timings.append(f"{outcome}-p95={times[math.ceil(.95 * len(times)) - 1]:.3f}ms")
    replay = replay_ime(rows, lists, offers) if ime else []
    samples = sorted(samples)
    coverage = []
    if offers is not None:
        existing = sum(row["expected"] in values for row, values in zip(rows, baseline))
        coverage = [f"offers={len(offered)}/{n}", f"candidate-gain={len(added)}/{n}",
                    f"coverage={existing}->{existing + len(added)}/{n}",
                    "offered-ids=" + (",".join(offered) or "-"),
                    "added-ids=" + (",".join(added) or "-")]
    print(label, f"worker-returned={first.count('returned')}/{n}",
          f"fallback={first.count('fallback')}/{n}", f"fixed={first.count('fixed')}/{n}",
          f"within40ms={sum(t <= 40 for t in samples)}/{n}", f"exact={hits}/{n}", f"p95={samples[math.ceil(.95 * n) - 1]:.3f}ms",
          f"over{budget}ms={sum(t > budget for t in samples)}/{n}", f"changed={len(changed)}/{n}",
          "ids=" + (",".join(changed) or "-"), "gained=" + (",".join(gained) or "-"),
          "lost=" + (",".join(lost) or "-"), *coverage, *replay, *timings, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    policy = parser.add_mutually_exclusive_group()
    policy.add_argument("--async-offers", action="store_true",
                        help="measure only background offers and probe disconnect recovery")
    policy.add_argument("--after-offer", action="store_true",
                        help="measure full conversion immediately after one background offer")
    parser.add_argument("--stdio-only", action="store_true",
                        help="omit the Unix socket recovery probe on restricted hosts")
    parser.add_argument("--replay-ime", action="store_true",
                        help="exercise standard Space reordering and Enter for conversions and unselected offers")
    args = parser.parse_args()
    summarize = functools.partial(report, ime=args.replay_ime)
    text = FIXTURE.read_text(encoding="utf-8")
    if hashlib.sha256(text.encode()).hexdigest() != FIXTURE_SHA256:
        raise SystemExit("unrecognized kana quality fixture")
    rows = list(csv.DictReader(text.splitlines(), delimiter="\t"))
    choice = os.environ.get("TSUGU_QUICK_RANK")
    if choice not in (None, "0", "1"):
        raise SystemExit("TSUGU_QUICK_RANK must be 0 or 1")
    baseline = measure(rows)
    summarize("dictionary", rows, baseline[0], baseline)
    for version in MODELS:
        path = verified_model(version)
        if args.after_offer:
            summarize(f"{version} convert after offer_async", rows, baseline[0],
                   measure(rows, path, offer_baseline=baseline[0]))
            continue
        if args.async_offers:
            summarize(f"{version} offer_async", rows, baseline[0],
                   measure(rows, path, op="offer_async", stdio_only=args.stdio_only), budget=500)
            continue
        for quick in (choice,) if choice else ("0", "1"):
            summarize(f"{version} quick={quick}", rows, baseline[0],
                   measure(rows, path, quick), quick == "1")
        summarize(f"{version} offer", rows, baseline[0], measure(rows, path, op="offer"))


if __name__ == "__main__":
    main()
