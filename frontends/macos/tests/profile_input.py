"""Offline latency and optional Darwin task sampling. Never reads application input."""
import argparse
import ctypes as c
import ctypes.util
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
BINARY = ROOT / "target/release/examples/event_profile"
LABELS = ("standard", "skk", "mixed", "queue-full")
WARM = re.compile(r"([a-z-]+) p50=(\d+) p95=(\d+) p99=(\d+) ns")


def output(*args):
    return subprocess.run(
        args, text=True, capture_output=True, check=True, timeout=90
    ).stdout.strip()


def parse_warm(text):
    timings = {}
    for row in text.splitlines():
        match = WARM.fullmatch(row)
        if not match or match[1] not in LABELS or match[1] in timings:
            raise ValueError("unexpected timing")
        values = list(map(int, match.groups()[1:]))
        if values != sorted(values):
            raise ValueError("invalid ordering")
        timings[match[1]] = dict(zip(("p50", "p95", "p99"), values))
    if set(timings) != set(LABELS):
        raise ValueError("incomplete replay")
    return timings


def replay():
    start = time.perf_counter_ns()
    cold = output(BINARY, "--first")
    elapsed = time.perf_counter_ns() - start
    match = re.fullmatch(r"first=(\d+) ns", cold)
    if not match:
        raise ValueError("missing cold result")
    return {
        "first_sequence_ns": int(match[1]),
        "fresh_process_wall_ns": elapsed,
        "warm_ns": parse_warm(output(BINARY)),
    }


# Darwin sys/proc_info.h, PROC_PIDTASKINFO. Only read RSS and CPU tick counters.
class Task(c.Structure):
    _fields_ = [
        ("virtual", c.c_uint64), ("resident", c.c_uint64),
        ("user", c.c_uint64), ("system", c.c_uint64),
        ("threads_user", c.c_uint64), ("threads_system", c.c_uint64),
        ("other", c.c_int32 * 12),
    ]


def task_info(lib, pid, name):
    proc_name = c.create_string_buffer(256)
    if lib.proc_name(pid, proc_name, len(proc_name)) <= 0 or proc_name.value != name.encode():
        raise ValueError("process changed")
    data = Task()
    if lib.proc_pidinfo(pid, 4, 0, c.byref(data), c.sizeof(data)) != c.sizeof(data):
        raise ValueError("task info unavailable")
    return data.resident, data.user + data.system, time.monotonic_ns()


def infer_hz(counter_delta, cpu_ns, mach_hz):
    # The hardware timebase and nanoseconds need different scale factors
    # on Apple Silicon. Fail closed if neither explains actual process CPU.
    if cpu_ns <= 0 or mach_hz <= 0:
        raise ValueError("bad calibration interval")
    observed = counter_delta * 1e9 / cpu_ns
    choices = {rate for rate in (mach_hz, 1_000_000_000)
               if abs(observed / rate - 1) < 0.10}
    if len(choices) != 1:
        raise ValueError("unknown CPU counter units")
    return choices.pop()


def process_name(lib, pid):
    # proc_name returns a byte count excluding NUL, or zero on failure.
    # It reports pbi_name with pbi_comm as fallback. Never print either.
    buf = c.create_string_buffer(256)
    count = lib.proc_name(pid, buf, len(buf))
    if not 0 < count == len(buf.value):
        raise ValueError("invalid process name")
    return buf.value.decode()


def calibrate(lib):
    hz = int(output("/usr/sbin/sysctl", "-n", "hw.tbfrequency"))
    pid = os.getpid()
    name = process_name(lib, pid)
    before = task_info(lib, pid, name)[1]
    start = time.process_time_ns()
    while time.process_time_ns() - start < 250_000_000:
        pass
    elapsed = time.process_time_ns() - start
    after = task_info(lib, pid, name)[1]
    return infer_hz(after - before, elapsed, hz)


def summarize(samples, hz):
    if len(samples) < 2 or any(rss <= 0 for rss, _, _ in samples) or any(
            end[1] < start[1] or end[2] <= start[2] for start, end in zip(samples, samples[1:])):
        raise ValueError("missing RSS or discontinuous counter")
    elapsed = samples[-1][2] - samples[0][2]
    ticks = samples[-1][1] - samples[0][1]
    if elapsed <= 0 or ticks < 0 or hz <= 0:
        raise ValueError("bad interval")
    return {
        "median_rss_bytes": int(statistics.median(r[0] for r in samples)),
        "peak_sampled_rss_bytes": max(r[0] for r in samples),
        "idle_cpu_percent_one_core": round(ticks / hz * 1e11 / elapsed, 5),
        "duration_ns": elapsed,
        "sample_count": len(samples),
    }


def idle(seconds):
    if sys.platform != "darwin":
        raise ValueError("requires Darwin")
    lib = c.CDLL(ctypes.util.find_library("proc") or "libproc.dylib")
    lib.proc_pidinfo.argtypes = [c.c_int, c.c_int, c.c_uint64, c.c_void_p, c.c_int]
    lib.proc_name.argtypes = [c.c_int, c.c_void_p, c.c_uint32]
    hz = calibrate(lib)
    tasks = {}
    for name in ("tsugu-ime", "tsugud"):
        # Refuse ambiguous ownership or multiple candidate processes.
        result = subprocess.run(["/usr/bin/pgrep", "-x", "-u", str(os.getuid()), name],
                                text=True, capture_output=True, timeout=5, check=False)
        if result.returncode == 1:
            continue
        if result.returncode or not result.stdout.strip().isdigit():
            raise ValueError("ambiguous target")
        tasks[name] = int(result.stdout.strip())
    if "tsugu-ime" not in tasks:
        raise ValueError("no active IME")
    samples = {name: [] for name in tasks}
    for i in range(seconds + 1):
        if i:
            time.sleep(1)
        for name, pid in tasks.items():
            samples[name].append(task_info(lib, pid, name))
    return {name: summarize(values, hz) for name, values in samples.items()}


def self_test():
    for rate in (24_000_000, 1_000_000_000):
        assert infer_hz(rate // 4, 250_000_000, 24_000_000) == rate
    for middle in [(0, 1, 1), (1, 3, 1), (1, 1, 0)]:
        try:
            summarize([(1, 0, 0), middle, (1, 2, 2)], 24_000_000)
        except ValueError:
            continue
        raise AssertionError("accepted broken intermediate sample")
    assert c.sizeof(Task) == 96
    sample = summarize([(100, 0, 10), (200, 24_000_000, 1_000_000_010)], 24_000_000)
    assert sample["idle_cpu_percent_one_core"] == 100.0
    assert sample["median_rss_bytes"] == 150
    text = "\n".join(f"{name} p50=3 p95=7 p99=10 ns" for name in LABELS)
    assert parse_warm(text)["standard"]["p99"] == 10
    for bad in (text + "\nunexpected payload", text.replace("p50=3", "p50=9"), ""):
        try:
            parse_warm(bad)
        except ValueError:
            continue
        raise AssertionError("unsafe report input")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--idle-seconds", type=int, default=0)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        print("Profile parser and counter checks passed.")
        return
    if not 1 <= args.runs <= 100 or not 0 <= args.idle_seconds <= 3600:
        parser.error("Use 1–100 runs and 0–3600 idle seconds.")
    arch = platform.machine()
    report = {
        "schema": 1,
        "architecture": arch if arch in {"arm64", "x86_64", "aarch64"} else "other",
        "host": sys.platform if sys.platform in {"linux", "darwin"} else "other",
        "dictionary": "sample",
        "events_per_warm_row": 20000,
        "warmup_events": 1000,
        "idle": idle(args.idle_seconds) if args.idle_seconds else None,
        "runs": [replay() for _ in range(args.runs)],
    }
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError, AttributeError):
        sys.exit("Profile incomplete. Verify the release example, platform and running Tsugu processes.")
