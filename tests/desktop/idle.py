"""Hosted macOS signed-process idle sampling and synthetic event replay.

After registering the staged bundle, build the release event_profile example.
This driver never selects a keyboard source, opens a document or sends events.
"""
from contextlib import ExitStack
import ctypes as c
import json
import math
import os
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "frontends/macos/tests"))
import profile_input as profile


class TrialError(RuntimeError):
    """Fixed diagnostics only. System exceptions may expose process paths."""


def require(condition, message):
    if not condition:
        raise TrialError(message)


def infer_hz(counter_delta, cpu_ns, mach_hz):
    # The hardware timebase and nanoseconds need different scale factors
    # on Apple Silicon. Fail closed if neither explains actual process CPU.
    require(cpu_ns > 0 and mach_hz > 0, "Invalid calibration interval.")
    observed = counter_delta * 1e9 / cpu_ns
    choices = {rate for rate in (mach_hz, 1_000_000_000)
               if abs(observed / rate - 1) < 0.10}
    require(len(choices) == 1, "Unknown Darwin task CPU counter units.")
    return choices.pop()


def process_name(lib, pid):
    # proc_name returns a byte count excluding NUL, or zero on failure.
    # It reports pbi_name with pbi_comm as fallback. Never print either.
    buf = c.create_string_buffer(256)
    count = lib.proc_name(pid, buf, len(buf))
    require(0 < count == len(buf.value), "Could not resolve the task name.")
    return buf.value.decode()


def calibrate(lib):
    hz = int(profile.output("/usr/sbin/sysctl", "-n", "hw.tbfrequency"))
    pid = os.getpid()
    name = process_name(lib, pid)
    before = profile.task_info(lib, pid, name)[1]
    start = time.process_time_ns()
    while time.process_time_ns() - start < 250_000_000:
        pass
    elapsed = time.process_time_ns() - start
    after = profile.task_info(lib, pid, name)[1]
    return infer_hz(after - before, elapsed, hz)


def verify_path(lib, pid, binary):
    buf = c.create_string_buffer(4096)
    require(lib.proc_pidpath(pid, buf, len(buf)) > 0 and
            Path(os.fsdecode(buf.value)).samefile(binary),
            "Process is outside the verified Tsugu bundle.")


def existing(binary):
    # Probe only these exact names in this disposable login. A name match
    # alone never authorizes sampling or sending a termination signal.
    name = "(tsugu-ime|Tsugu)" if binary.name == "tsugu-ime" else "tsugud"
    result = subprocess.run(["/usr/bin/pgrep", "-u", str(os.getuid()), "-x", name],
                            capture_output=True, timeout=5)
    if result.returncode == 1:
        return None
    require(result.returncode == 0 and result.stdout.strip().isdigit(),
            "Ambiguous or unavailable Tsugu process list.")
    return int(result.stdout)


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)


def start(stack, lib, binary, env):
    pid = existing(binary)
    child = None
    if pid is None:
        child = subprocess.Popen([binary], env=env, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        stack.callback(stop, child)
        pid = child.pid
    time.sleep(2)
    require(child is None or child.poll() is None, "Signed process exited during startup.")
    verify_path(lib, pid, binary)
    name = process_name(lib, pid)
    require(name == binary.name or (name == "Tsugu" and binary.name == "tsugu-ime"),
            "Unexpected executable name.")
    return pid, name, child


def p99(values):
    return sorted(values)[math.ceil(0.99 * len(values)) - 1]


def summarize(rows, hz):
    require(len(rows) == 61 and all(row[0] > 0 for row in rows), "Incomplete idle samples.")
    summary = profile.summarize(rows, hz)
    require(summary["duration_ns"] >= 60_000_000_000, "Idle interval too short.")
    summary["p99_rss_bytes"] = p99([row[0] for row in rows])
    summary["p99_interval_cpu_percent_one_core"] = p99([
        profile.summarize([a, b], hz)["idle_cpu_percent_one_core"]
        for a, b in zip(rows, rows[1:])
    ])
    return summary


def trial():
    require(sys.platform == "darwin" and os.getuid() != 0 and all(
        os.getenv(key) == value for key, value in {
            "GITHUB_ACTIONS": "true", "CI": "true", "RUNNER_OS": "macOS",
            "RUNNER_ENVIRONMENT": "github-hosted"
        }.items()), "Requires an isolated GitHub-hosted macOS runner.")
    require(profile.BINARY.is_file(), "Missing release event_profile example.")
    profile.output(ROOT / "target/debug/xtask", "doctor")
    directory = (Path.home() / "Library/Input Methods/Tsugu.app/Contents/MacOS").resolve(strict=True)
    lib = c.CDLL("/usr/lib/libproc.dylib")
    lib.proc_pidinfo.argtypes = [c.c_int, c.c_int, c.c_uint64, c.c_void_p, c.c_int]
    lib.proc_name.argtypes = lib.proc_pidpath.argtypes = [c.c_int, c.c_void_p, c.c_uint32]
    hz = calibrate(lib)
    # Keep Unix socket paths short. Never load a personal model or dictionary.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="tg-") as state, ExitStack() as stack:
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env.update(TSUGU_HOME=state, TSUGU_LAZY_MODELS="1")
        tasks = {name: start(stack, lib, directory / name, env)
                 for name in ("tsugud", "tsugu-ime")}
        rows = {name: [] for name in tasks}
        for i in range(61):
            if i:
                time.sleep(1)
            for role, (pid, name, child) in tasks.items():
                require(child is None or child.poll() is None, "Owned process stopped.")
                verify_path(lib, pid, directory / role)
                rows[role].append(profile.task_info(lib, pid, name))
        idle = {role: summarize(values, hz) for role, values in rows.items()}
        launched = {role: child is not None for role, (_, _, child) in tasks.items()}

    # The keyboard replay measures portable session work, excluding the GUI.
    runs = [profile.replay() for _ in range(5)]
    return {"schema": 1, "cpu_counter_hz": hz, "started_by_test": launched,
            "idle": idle, "synthetic_replays": runs, "median_p99_ns": {
                name: statistics.median(r["warm_ns"][name]["p99"] for r in runs)
                for name in profile.LABELS}}


def self_test():
    profile.self_test()
    for rate in (24_000_000, 1_000_000_000):
        require(infer_hz(rate // 4, 250_000_000, 24_000_000) == rate,
                "CPU calibration failed.")
        rows = [(100 + i, i * rate // 100, i * 1_000_000_000) for i in range(61)]
        result = summarize(rows, rate)
        require(result["p99_rss_bytes"] == 160 and
                result["p99_interval_cpu_percent_one_core"] == 1.0 and
                result["idle_cpu_percent_one_core"] == 1.0, "Percentile check failed.")
    for check in [lambda: infer_hz(1, 250_000_000, 24_000_000),
                  lambda: summarize(rows[:-1], rate)]:
        try:
            check()
        except RuntimeError:
            continue
        raise RuntimeError("Incomplete evidence accepted.")


if __name__ == "__main__":
    try:
        self_test()
        if sys.argv[1:] == ["--self-test"]:
            print("Task units, sample validation and percentile preflight passed.")
        elif len(sys.argv) == 1:
            signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
            print(json.dumps(trial(), sort_keys=True, allow_nan=False))
        else:
            sys.exit("Use no arguments on hosted macOS or --self-test.")
    except TrialError as error:
        sys.exit(str(error))
    except (Exception, KeyboardInterrupt):
        sys.exit("Idle sampling incomplete. Check bundle, process permissions and replay build.")
