"""Exercise a real launch agent in an empty disposable macOS login."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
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


def task(*args):
    print("Deployment trial", args[0], flush=True)
    require(run(TOOL, *args), "Deployment command failed.")


def ask(op, **fields):
    request = dict(op=op, scope="trial", language="rust", prefix="sample", **fields)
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
    task("install")
    task("doctor")
    old = await_service("")
    ask("learn", value="retained")
    require(ask("complete") == "retained", "Could not learn synthetic value.")
    require(run("launchctl", "kill", "SIGKILL", SERVICE), "Could not inject service failure.")
    await_service("retained", old)
    print("Daemon recovered with persisted history.", flush=True)
    task("backup", "trial")
    ask("reset")
    require(ask("complete") == "", "Reset failed.")
    task("restore", "trial")
    await_service("retained")
    for action in ("upgrade", "rollback"):
        previous = socket_identity()
        task(action)
        task("doctor")
        await_service("retained", previous)
    task("uninstall")
    require(not any(os.path.lexists(p) for p in [*locations[:3], PLIST])
            and not run("launchctl", "print", SERVICE)
            and (DATA / "history.db").is_file(), "Uninstall postcondition failed.")
    print("Deployment, crash recovery, history restore and removal passed.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Deployment probe incomplete.")
