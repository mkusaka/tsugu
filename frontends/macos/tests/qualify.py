"""Offline desktop qualification. With no flags, only run safe fixture checks."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

sys.dont_write_bytecode = True
import gui
import profile_input as profile

AUTOMATED = ("textedit", *gui.IDS)
HOSTS = (*AUTOMATED, "chrome", "slack", "chatgpt", "terminal", "ghostty", "mail")
MANUAL = tuple(f"{host}/{dictionary}" for host in HOSTS
               for dictionary in ("sample", "private"))
CHECKS = ("key-latency", "dictionary-latency", "neural-fallback", "idle",
          "energy", "english-tab", "japanese-tab", "code-completion",
          "offline-isolation", "daily-use")
ROWS = (*AUTOMATED, "profile", *MANUAL, *CHECKS)
STATES = ("pass", "fail", "blocked", "not run")
IME_MAX_BYTES = 200_000_000


def over_budget(data):
    return data["idle"]["tsugu-ime"]["peak_sampled_rss_bytes"] > IME_MAX_BYTES


def valid_profile(data):
    """Do not count a partial sample, absent daemon or unknown fields."""
    def integer(value):
        return type(value) is int and value >= 0

    if not isinstance(data, dict) or set(data) != {"runs", "idle"}:
        return False
    idle, runs = data["idle"], data["runs"]
    if not isinstance(idle, dict) or set(idle) != {"tsugu-ime", "tsugud"}:
        return False
    for sample in idle.values():
        fields = {"median_rss_bytes", "peak_sampled_rss_bytes", "duration_ns", "sample_count"}
        if not isinstance(sample, dict) or set(sample) != fields | {"idle_cpu_percent_one_core"}:
            return False
        cpu = sample["idle_cpu_percent_one_core"]
        if type(cpu) not in (float, int) or not math.isfinite(cpu) or cpu < 0:
            return False
        if not all(integer(sample[key]) for key in fields):
            return False
        if sample["sample_count"] != 61 or sample["duration_ns"] < 60_000_000_000:
            return False
        if not 0 < sample["median_rss_bytes"] <= sample["peak_sampled_rss_bytes"]:
            return False
    if not isinstance(runs, list) or len(runs) != 5:
        return False
    for run in runs:
        fields = {"first_sequence_ns", "fresh_process_wall_ns"}
        if not isinstance(run, dict) or set(run) != fields | {"warm_ns"}:
            return False
        if not all(integer(run[key]) and run[key] > 0 for key in fields):
            return False
        warm = run["warm_ns"]
        if not isinstance(warm, dict) or set(warm) != set(profile.LABELS):
            return False
        for points in warm.values():
            if not isinstance(points, dict) or set(points) != {"p50", "p95", "p99"}:
                return False
            if not all(map(integer, points.values())) or not points["p50"] <= points["p95"] <= points["p99"]:
                return False
    return True


def report(results, measurements=None):
    # Reconstruct a closed schema. Never serialize prompts, process output,
    # user-supplied names, document content or diagnostic strings.
    if set(results) - set(ROWS) or any(state not in STATES for state in results.values()):
        raise ValueError("invalid result")
    rows = {row: results.get(row, "not run") for row in ROWS}
    if (rows["profile"] == "pass") != (measurements is not None):
        raise ValueError("missing or unexpected profile")
    if measurements is not None and not valid_profile(measurements):
        raise ValueError("incomplete profile")
    # Keep a complete measurement even if it disproves the idle claim.
    # The daemon is reported separately and has no IME residency ceiling.
    if measurements is not None and over_budget(measurements):
        rows["idle"] = "fail"
    counts = {state: list(rows.values()).count(state) for state in STATES}
    return {"schema": 1, "rows": rows, "counts": counts,
            "complete": counts["pass"] == len(rows), "profile": measurements}


def measure():
    # These readers return fixed keys and numbers only. Missing IME, malformed
    # event output or an ambiguous sampling target invalidates the trial.
    idle = profile.idle(60)
    runs = [profile.replay() for _ in range(5)]
    data = {"idle": idle, "runs": runs}
    if not valid_profile(data):
        raise ValueError("incomplete profile")
    return data


def automate(target):
    if target == "textedit":
        trial = subprocess.run(
            ["/usr/bin/osascript", Path(__file__).with_name("textedit.applescript")],
            capture_output=True, timeout=60, check=True,
        )
        if trial.stdout.strip() != b"TextEdit smoke test passed":
            raise RuntimeError("unexpected TextEdit response")
    elif target in gui.IDS:
        gui.run(target)
    else:
        raise ValueError("unsupported automation target")


def ask(label, options):
    while True:
        answer = input(f"{label} [{' / '.join(options)}] ").strip()
        if answer in options:
            return answer


def live():
    print("Dedicated offline test login only. Read TRIALS.md first.")
    print("Select Tsugu, close existing documents and keep all accounts signed out.")
    if ask("Confirm isolated test login", ("confirm", "stop")) != "confirm":
        return 2
    results = {}
    data = None
    # Each run gets an exclusive mode-0600 file. Never merge stale passes.
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=Path.home(),
                                     prefix=".tsugu-trials-", suffix=".json",
                                     delete=False) as stream:
        try:
            for row in ROWS:
                if row in AUTOMATED or row == "profile":
                    label = ("Sample idle for 60 seconds then replay five times"
                             if row == "profile" else f"Drive a fresh {row} fixture")
                    choice = ask(label, ("run", "blocked", "skip"))
                    if choice != "run":
                        results[row] = "blocked" if choice == "blocked" else "not run"
                        continue
                    try:
                        if row == "profile":
                            data = measure()
                        else:
                            automate(row)
                        results[row] = "pass"
                    except (OSError, RuntimeError, ValueError, AttributeError,
                            subprocess.SubprocessError):
                        results[row] = "fail"
                else:
                    results[row] = ask(f"Manual result for {row}", STATES)
                if row == "profile" and data is not None and over_budget(data):
                    results["idle"] = "fail"
                    print("IME peak RSS exceeded 200 MB. Restore the alternate input source.")
                    break
                if results[row] == "fail":
                    print("Stop and restore the alternate input source.")
                    break
        except (KeyboardInterrupt, EOFError):
            print("Interrupted. Untested rows remain open.")
        evidence = report(results, data)
        json.dump(evidence, stream, indent=2, sort_keys=True, allow_nan=False)
        stream.write("\n")
        print("Private record saved in the home directory:", Path(stream.name).name)
        print(json.dumps(evidence["counts"], sort_keys=True))
        return 0 if evidence["complete"] else 1


def allowed(live_flag, dedicated, platform, interactive, uid):
    return live_flag and dedicated and platform == "darwin" and interactive and uid != 0


def self_test():
    if not __debug__:
        raise RuntimeError("preflight requires Python assertions")
    gui.preflight()
    profile.self_test()
    assert not report({})["complete"]
    assert len(ROWS) == len(set(ROWS))
    full = dict.fromkeys(ROWS, "pass")
    sample = profile.summarize([(10, i, i * 1_000_000_000) for i in range(61)], 24_000_000)
    run = {"first_sequence_ns": 1, "fresh_process_wall_ns": 2, "warm_ns": {
        name: {"p50": 1, "p95": 2, "p99": 3} for name in profile.LABELS}}
    measured = {"idle": {"tsugu-ime": sample, "tsugud": sample}, "runs": [run] * 5}
    assert report(full, measured)["complete"]
    peak = {**sample, "peak_sampled_rss_bytes": IME_MAX_BYTES}
    excess = {**sample, "peak_sampled_rss_bytes": IME_MAX_BYTES + 1}
    boundary = {**measured, "idle": {"tsugu-ime": peak, "tsugud": excess}}
    assert report(full, boundary)["complete"]
    over = {**measured, "idle": {"tsugu-ime": excess, "tsugud": sample}}
    verdict = report(full, over)
    assert not verdict["complete"] and verdict["counts"]["fail"] == 1
    assert verdict["rows"]["idle"] == "fail" and verdict["rows"]["profile"] == "pass"
    assert full["idle"] == "pass" and verdict["profile"] == over
    assert not valid_profile({**measured, "runs": []})
    assert not valid_profile({**measured, "idle": {"tsugu-ime": sample}})
    assert not valid_profile({**measured, "runs": [{**run, "path": "private"}] * 5})
    for row in ROWS:
        for status in ("blocked", "fail", "not run"):
            results = {**full, row: status}
            data = None if row == "profile" else measured
            assert not report(results, data)["complete"]
    for results in ({"unexpected": "pass"}, {"chrome/sample": "private text"}, full):
        try:
            report(results)
        except ValueError:
            continue
        raise AssertionError("invalid evidence accepted")
    valid = [True, True, "darwin", True, 501]
    assert allowed(*valid)
    for index, bad in enumerate((False, False, "linux", False, 0)):
        args = valid.copy()
        args[index] = bad
        assert not allowed(*args)

    with patch.object(subprocess, "run") as runner, patch.object(gui, "run") as drive:
        for host in set(HOSTS) - set(AUTOMATED):
            try:
                automate(host)
            except ValueError:
                continue
            raise AssertionError("manual host reached automation")
        runner.assert_not_called()
        drive.assert_not_called()
    print("Qualification preflight passed. No live trial recorded.")


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--dedicated-login", action="store_true")
    args = parser.parse_args()
    if (args.live or args.dedicated_login) and not allowed(
        args.live, args.dedicated_login, sys.platform,
        sys.stdin.isatty() and sys.stdout.isatty(), os.getuid()
    ):
        parser.error("Live trials require --live --dedicated-login in an interactive macOS test login.")
    self_test()
    return live() if args.live else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, subprocess.SubprocessError, ValueError,
            AssertionError, EOFError, KeyboardInterrupt):
        sys.exit("Qualification incomplete. Check fixtures, permissions and the test login.")
