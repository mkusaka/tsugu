"""Exercise a real launch agent in an empty disposable macOS login."""
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

HOME = Path.home()
DATA = HOME / ".tsugu"
APP = HOME / "Library/Input Methods/Tsugu.app"
LABEL = "org.tsugu.tsugud"
PLIST = HOME / "Library/LaunchAgents" / (LABEL + ".plist")
SERVICE = f"gui/{os.getuid()}/{LABEL}"
TOOL = "target/debug/xtask"


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def run(*args):
    return subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, timeout=360).returncode == 0


def task(*args, tool=TOOL):
    print("Deployment trial", args[0], flush=True)
    require(run(tool, *args), "Deployment command failed.")


def ask(op, prefix="sample", **fields):
    request = dict(op=op, scope="trial", language="rust", prefix=prefix, **fields)
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(2)
        conn.connect(str(DATA / "tsugu.sock"))
        conn.sendall(json.dumps(request).encode() + b"\n")
        with conn.makefile("rb") as reply:
            return json.loads(reply.readline(65536))


def socket_identity():
    metadata = (DATA / "tsugu.sock").stat()
    return (metadata.st_dev, metadata.st_ino, metadata.st_ctime_ns)


def await_service(expected, previous=None):
    deadline = time.monotonic() + 35
    while time.monotonic() < deadline:
        try:
            identity = socket_identity()
            if identity != previous and run("launchctl", "print", SERVICE):
                require(ask("complete") == expected, "Unexpected persisted completion.")
                return identity
        except (OSError, ValueError):
            pass
        time.sleep(.2)
    sys.exit("Fresh launchd socket unavailable.")


def binaries(app):
    return tuple(hashlib.sha256((app / "Contents/MacOS" / name).read_bytes()).digest()
                 for name in ("tsugu-ime", "tsugud"))


def check_transition(old, new, installed, previous):
    require(all(a != b for a, b in zip(old, new)), "Expected two distinct builds of each binary.")
    require(installed == new and previous == old, "Unexpected installed or fallback binaries.")


# Synthetic explicit registrations. Only use inside the empty trial profile.
REGISTERED = "う\t0\t0\t1\t宇\n"
# The old reader must ignore the condition, keep the ordinary stem and
# continue to the following unrelated registration.
ADDED = "#okuri-v1\tかk\tく\t描\nかk\t0\t0\t0\t描\nい\t0\t0\t1\t伊\n"


def check_registration(reply, expected):
    require(isinstance(reply, str), "Conversion did not return a candidate list.")
    candidates = json.loads(reply)
    require(isinstance(candidates, list) and candidates and candidates[0] == expected,
            "Registration not found after restart.")


def history_trial(old, new):
    """Exercise the database round trip without installing either daemon."""
    require(old.read_bytes() != new.read_bytes(), "Expected different daemon builds.")
    with tempfile.TemporaryDirectory() as home:
        overlay = Path(home) / "registered.tsv"
        overlay.write_text(REGISTERED, encoding="utf-8")
        for index, binary in enumerate((old, new, old)):
            requests = [("complete", "sample", None), ("complete", "new", None)]
            if index < 2:
                requests.append(("learn", ("sample", "new")[index], ("retained", "追加")[index]))
            frames = b"".join(json.dumps(dict(op=op, scope="trial", language="rust",
                prefix=prefix, **({"value": value} if value else {}))).encode() + b"\n"
                for op, prefix, value in requests)
            probes = [("う", "宇")] + ([("かk", "描"), ("い", "伊")] if index == 2 else [])
            for reading, _ in probes:
                frames += json.dumps(dict(op="convert", scope="trial", language="rust", prefix="sample", value=reading)).encode() + b"\n"
            result = subprocess.run([binary.resolve(), "--stdio"], input=frames,
                                    env={"TSUGU_HOME": home, "HOME": home},
                                    capture_output=True, check=True, timeout=30)
            answers = [json.loads(line) for line in result.stdout.splitlines()]
            require(len(answers) == len(requests) + len(probes) and answers[:2] ==
                    [["", ""], ["retained", ""], ["retained", "追加"]][index],
                    "Cross-build history mismatch.")
            for reply, (_, expected) in zip(answers[len(requests):], probes):
                check_registration(reply, expected)
            if index == 1:
                with overlay.open("a", encoding="utf-8") as log:
                    log.write(ADDED)
    print("Baseline, upgrade and rollback history and registrations verified over stdio.")


def main():
    require(sys.platform == "darwin" and os.getuid() != 0 and all(
        os.getenv(k) == v for k, v in dict(CI="true", RUNNER_OS="macOS",
            RUNNER_ENVIRONMENT="github-hosted", GITHUB_ACTIONS="true").items()),
        "Requires a disposable macOS runner.")
    locations = [APP, APP.with_name(".Tsugu.previous"), APP.with_name(".Tsugu.staging.app"),
                 DATA, HOME / ".tsugu-backups", PLIST]
    require(not any(os.path.lexists(p) for p in locations)
            and not any(k.startswith("TSUGU_") for k in os.environ)
            and not run("launchctl", "print", SERVICE), "Expected an empty login.")
    baseline = Path(os.environ["RUNNER_TEMP"]) / "tsugu-baseline"
    task("install", tool=baseline / TOOL)
    original = binaries(baseline / "target/bundle/Tsugu.app")
    require(binaries(APP) == original, "Incorrect baseline installation.")
    task("doctor")
    old = await_service("")
    ask("learn", value="retained")
    require(ask("complete") == "retained", "Could not learn synthetic value.")
    overlay = DATA / "registered.tsv"
    with overlay.open("x", encoding="utf-8") as log:
        os.fchmod(log.fileno(), 0o600)
        log.write(REGISTERED)
    require(run("launchctl", "kill", "SIGKILL", SERVICE), "Could not inject service failure.")
    await_service("retained", old)
    check_registration(ask("convert", value="う"), "宇")
    print("Daemon recovered with persisted history.", flush=True)
    task("backup", "trial")
    overlay.write_text(ADDED, encoding="utf-8")
    ask("reset")
    require(ask("complete") == "", "Reset failed.")
    task("restore", "trial")
    await_service("retained")
    require(overlay.read_bytes() == REGISTERED.encode(), "Registration restore mismatch.")
    require(overlay.stat().st_mode & 0o077 == 0, "Restored registration permissions changed.")
    check_registration(ask("convert", value="う"), "宇")
    installed = original
    for action in ("upgrade", "rollback"):
        previous = socket_identity()
        task(action)
        task("doctor")
        await_service("retained", previous)
        expected = binaries(Path("target/bundle/Tsugu.app")) if action == "upgrade" else original
        check_transition(installed, expected, binaries(APP), binaries(locations[1]))
        check_registration(ask("convert", value="う"), "宇")
        if action == "rollback":
            check_registration(ask("convert", value="かk"), "描")
            check_registration(ask("convert", value="い"), "伊")
        if action == "upgrade":
            with overlay.open("a", encoding="utf-8") as log:
                log.write(ADDED)
            ask("learn", prefix="new", value="追加")
        require(ask("complete", prefix="new") == "追加", "Upgrade history unavailable.")
        installed = expected
    task("uninstall")
    require(not any(os.path.lexists(p) for p in [*locations[:3], PLIST])
            and not run("launchctl", "print", SERVICE)
            and (DATA / "history.db").is_file(), "Uninstall postcondition failed.")
    require(overlay.read_bytes() == (REGISTERED + ADDED).encode(), "Registration removal mismatch.")
    print("Deployment, crash recovery, history restore and removal passed.")


if __name__ == "__main__":
    try:
        if len(sys.argv) == 4 and sys.argv[1] == "--history":
            history_trial(Path(sys.argv[2]), Path(sys.argv[3]))
        else:
            require(len(sys.argv) == 1, "Expected --history BASELINE CURRENT or no arguments.")
            main()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Deployment probe incomplete.")
