"""Exercise overlapping Qwen FIM RPCs against a disposable release daemon.

Run from the repository root with TSUGU_MODEL set to the public Q4_K_M
fixture. --preflight only checks framing and the model over a Unix socketpair
attached to --stdio. --eviction checks automatic idle release and reload
using a fresh daemon on the same transport. --dual-eviction V1 or V2 adds
the corresponding verified zenz fixture and requires a neural offer before
and after eviction. The default requires the daemon's actual Unix listener.
"""
import hashlib
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import time

PREFIX = "fn add(a: i32, b: i32) -> i32 {\n    "
SUFFIX = "\n}\n"
DIGEST = "1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32"
BODY = "a + b"


def require(condition, reason):
    if not condition:
        raise SystemExit("Qwen socket check failed: " + reason)


def request(scope, op="complete", **kwargs):
    return dict(scope=scope, op=op, language="rust", prefix=PREFIX, suffix=SUFFIX, **kwargs)


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError
    return seconds


def send(client, payload, deadline):
    client.settimeout(remaining(deadline))
    client.sendall(json.dumps(payload).encode() + b"\n")


def receive(client, deadline):
    frame = bytearray()
    while len(frame) < 65536:
        client.settimeout(remaining(deadline))
        chunk = client.recv(65536 - len(frame))
        require(chunk, "incomplete response")
        frame.extend(chunk)
        if b"\n" in chunk:
            require(frame.count(b"\n") == 1 and frame.endswith(b"\n"), "extra frame")
            result = json.loads(frame)
            require(isinstance(result, str), "wrong response type")
            return result
    raise SystemExit("Qwen socket check failed: oversized response")


def preflight(call):
    def loaded():
        return json.loads(call(request("probe", "status")))["completion"]

    require(loaded() is False, "expected lazy loading")
    require(call(request("probe", "warm")) == "", "warm response")
    deadline = time.monotonic() + 40
    while not loaded():
        time.sleep(min(.05, remaining(deadline)))
    require(call(request("probe")) == BODY, "reference completion")
    require(call(request("probe", "reset")) == "", "initial reset")
    start = time.monotonic()
    preview = call(request("brief", "preview"))
    elapsed = (time.monotonic() - start) * 1000
    require(preview.strip() and BODY.startswith(preview), "preview diverged")
    require(call(request("brief")) == BODY, "preview leaked into full answer")
    require(call(request("brief", "preview")) == BODY, "full answer replay")
    print(f"Qwen preview {elapsed:.2f} ms, {len(preview)} bytes. Full completion verified.")
    print("Qwen model and protocol preflight passed.", flush=True)


def preview_latency(call):
    # Every trial starts in a new scope to exclude exact and KV replay.
    # Compare a full cold-scope request and the shorter automatic request
    # in alternating order. Report transport time before any UI rendering.
    times = {"complete": [], "preview": []}
    short = 0
    for i in range(20):
        for op in (list(times) if i % 2 == 0 else list(reversed(times))):
            message = request(f"timed-{op}-{i}", op)
            start = time.perf_counter_ns()
            result = call(message)
            times[op].append((time.perf_counter_ns() - start) / 1e6)
            if op == "complete":
                require(result == BODY, "timed full answer")
            else:
                require(result.strip() and BODY.startswith(result), "timed preview")
                short += int(result != BODY)
    for op, samples in times.items():
        samples.sort()
        print(f"Fresh scope {op} n=20 p50_ms={samples[9]:.2f} p95_ms={samples[18]:.2f}")
    print(f"Shortened previews {short}/20", flush=True)


def overlap(connect, call):
    # Send before reading either reply. The daemon runs independent socket
    # workers. Its Rust tests also check the exact number of model launches.
    for label, disconnect in [("duplicates", None), ("cancel-first", 0),
                              ("cancel-second", 1), ("reset", None)]:
        start = time.monotonic()
        deadline = start + 12
        msg = request(label)
        with connect(deadline) as first, connect(deadline) as second:
            send(first, msg, deadline)
            time.sleep(.01)
            send(second, msg, deadline)
            pair = [first, second]
            # A completed reply would make cancellation or revocation vacuous.
            require(not select.select(pair, [], [], .02)[0], "no overlap in " + label)
            if disconnect is not None:
                pair[disconnect].close()
                require(receive(pair[1 - disconnect], deadline) == BODY, label)
            elif label == "reset":
                require(call(request(label, "reset")) == "", "reset response")
                for client in pair:
                    require(receive(client, deadline) == "", "stale response after reset")
                require(call(msg) == BODY, "fresh completion after reset")
            else:
                for client in pair:
                    require(receive(client, deadline) == BODY, label)
        print(f"{label} passed in {time.monotonic() - start:.3f} s", flush=True)

    # Identical raw input in different scopes must still respect a private
    # learned answer. Resetting that scope returns it to neural inference.
    require(call(request("local", "learn", value="b + a")) == "", "learn response")
    deadline = time.monotonic() + 12
    with connect(deadline) as left, connect(deadline) as right:
        send(left, request("independent"), deadline)
        send(right, request("local"), deadline)
        require(receive(right, deadline) == "b + a", "missing scope-local answer")
        require(receive(left, deadline) == BODY, "scope leak")
    require(call(request("local", "reset")) == "", "scope reset")
    deadline = time.monotonic() + 12
    with connect(deadline) as left, connect(deadline) as right:
        send(left, request("other"), deadline)
        send(right, request("local"), deadline)
        for client in (left, right):
            require(receive(client, deadline) == BODY, "distinct cold scopes")
    print("Distinct scopes and post-reset inference passed.", flush=True)


def resident_bytes(daemon):
    # Only sample our own live subprocess. Never enumerate other processes.
    require(daemon.poll() is None, "missing idle daemon")
    if sys.platform == "darwin":
        import ctypes as c
        from desktop.idle import profile, verify_path
        lib = c.CDLL("/usr/lib/libproc.dylib")
        lib.proc_pidinfo.argtypes = [c.c_int, c.c_int, c.c_uint64, c.c_void_p, c.c_int]
        lib.proc_name.argtypes = lib.proc_pidpath.argtypes = [c.c_int, c.c_void_p, c.c_uint32]
        verify_path(lib, daemon.pid, Path("target/release/tsugud").resolve())
        return profile.task_info(lib, daemon.pid, "tsugud")[0]
    if sys.platform == "linux":
        fields = Path(f"/proc/{daemon.pid}/statm").read_text().split()
        return int(fields[1]) * os.sysconf("SC_PAGE_SIZE")
    raise SystemExit("Unsupported process sampler")


def idle_release(call, daemon, version):
    def status():
        return json.loads(call(request("idle", "status")))

    empty = {"completion": False, "conversion": False}
    ready = {"completion": True, "conversion": bool(version)}

    def warm(phase):
        start = time.monotonic()
        deadline = start + 40
        while status() != ready:
            require(call(request("idle", "warm")) == "", "idle warm")
            time.sleep(min(.1, remaining(deadline)))
        loaded = time.monotonic()
        require(call(request("idle")) == BODY, "idle reference completion")
        completed = time.monotonic()
        if version:
            # The bundled dictionary has only the reading. A returned
            # dictionary fallback alone cannot prove neural recovery.
            reading = "みずをのむ"
            offer = dict(scope="idle", language="kana", op="offer_async", value=reading)
            for attempt in range(1, 11):
                candidates, extra = json.loads(call(offer))
                require(candidates == [reading], "unexpected dictionary candidates")
                if extra is not None:
                    require(extra == "水を飲む", "incorrect neural offer")
                    break
            else:
                raise SystemExit("Qwen socket check failed: missing neural offer")
            print(json.dumps(dict(zenz=version, phase=phase,
                                  warm_ms=round((loaded - start) * 1000, 2),
                                  qwen_ms=round((completed - loaded) * 1000, 2),
                                  offer_calls=attempt,
                                  offer_total_ms=round((time.monotonic() - completed) * 1000, 2))),
                  flush=True)
        require(status() == ready, "model released during inference")

    require(status() == empty, "unexpected eager load")
    samples = {"cold": resident_bytes(daemon)}
    warm("loaded")
    samples["loaded"] = resident_bytes(daemon)
    start = time.monotonic()
    # Do not touch the daemon while its idle timer is running.
    time.sleep(21)
    require(status() == empty, "model still loaded after two idle periods")
    require(daemon.poll() is None, "daemon exited during eviction")
    samples["released"] = resident_bytes(daemon)
    print("Automatic idle eviction confirmed after", round(time.monotonic() - start, 1), "seconds")
    warm("reloaded")
    samples["reloaded"] = resident_bytes(daemon)
    require(all(n > 0 for n in samples.values()), "missing RSS sample")
    print(json.dumps({"daemon_rss_bytes": samples}))
    print("Reloaded model produced the exact arithmetic completion.")


def run(home, model, only_preflight, eviction=False, version=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
    env.update(TSUGU_HOME=home, TSUGU_MODEL=model, TSUGU_LAZY_MODELS="1",
               TSUGU_COMPLETION_MS="10000", RAYON_NUM_THREADS="4",
               TSUGU_BACKEND=os.getenv("TSUGU_BACKEND", "cpu"),
               TSUGU_PREPARE_MIB=os.getenv("TSUGU_PREPARE_MIB", "0"))
    if eviction:
        env["TSUGU_IDLE_SECONDS"] = "10"
    if version:
        from daemon_quality import verified_model
        env["TSUGU_KANA_MODEL"] = verified_model(version)
    address = Path(home) / "tsugu.sock"
    limit = time.monotonic() + (150 if version else 120)

    def connect(deadline):
        client = socket.socket(socket.AF_UNIX)
        try:
            client.settimeout(remaining(min(limit, deadline)))
            client.connect(str(address))
            return client
        except OSError:
            client.close()
            raise

    with_pair = socket.socketpair() if only_preflight else (None, None)
    local, remote = with_pair
    try:
        cmd = ["target/release/tsugud"]
        if only_preflight:
            cmd.append("--stdio")
        channel = remote if only_preflight else subprocess.DEVNULL
        with subprocess.Popen(cmd, env=env, stdin=channel, stdout=channel,
                              stderr=subprocess.DEVNULL) as daemon:
            try:
                if remote:
                    remote.close()
                else:
                    startup = time.monotonic() + 10
                    while not address.is_socket():
                        require(daemon.poll() is None, "daemon exited before bind")
                        time.sleep(min(.02, remaining(startup)))

                def call(payload):
                    deadline = min(limit, time.monotonic() + 12)
                    if local:
                        send(local, payload, deadline)
                        return receive(local, deadline)
                    with connect(deadline) as client:
                        send(client, payload, deadline)
                        return receive(client, deadline)

                if eviction:
                    idle_release(call, daemon, version)
                    return
                preflight(call)
                if not only_preflight:
                    overlap(connect, call)
                    print("Preview preparation budget MiB", int(env["TSUGU_PREPARE_MIB"]))
                    preview_latency(call)
                require(call(request("probe", "unload")) == "", "unload response")
                require(json.loads(call(request("probe", "status")))["completion"] is False,
                        "model not unloaded")
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    try:
                        daemon.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        daemon.kill()
                        daemon.wait(timeout=3)
    finally:
        for endpoint in with_pair:
            if endpoint:
                endpoint.close()


if __name__ == "__main__":
    args = sys.argv[1:]
    require(args in ([], ["--preflight"], ["--eviction"],
                     ["--dual-eviction", "V1"], ["--dual-eviction", "V2"]), "unexpected arguments")
    version = args[1] if len(args) == 2 else None
    try:
        fixture = os.getenv("TSUGU_MODEL")
        require(fixture and Path(fixture).is_file(), "missing model")
        digest = hashlib.sha256()
        with open(fixture, "rb") as source:
            for block in iter(lambda: source.read(1 << 20), b""):
                digest.update(block)
        require(digest.hexdigest() == DIGEST, "unexpected fixture")
        with tempfile.TemporaryDirectory(prefix="tg-", dir="/tmp") as state:
            run(state, fixture, bool(args), args == ["--eviction"] or bool(version), version)
        # Compare the same fresh-scope RPC with fully prepared matrices on
        # a disposable Apple runner. Only this test process opts in.
        if (not sys.argv[1:] and os.getenv("RUNNER_ENVIRONMENT") == "github-hosted"
                and os.getenv("RUNNER_OS") == "macOS" and os.getenv("TSUGU_BACKEND") == "accelerate"
                and os.getenv("TSUGU_PREPARE_MIB") == "384"):
            os.environ["TSUGU_PREPARE_MIB"] = "2048"
            with tempfile.TemporaryDirectory(prefix="tg-", dir="/tmp") as state:
                run(state, fixture, False)
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        sys.exit("Qwen socket check failed: " + type(error).__name__)
