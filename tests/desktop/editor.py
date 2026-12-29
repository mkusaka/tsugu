"""Launch a real editor and daemon using only temporary synthetic documents."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
STAGES = ["started", "activated", "configured", "committed-ready", "committed",
          "excluded-ready", "excluded", "reactivated-ready", "reactivated"]
REASONS = {"trust", "extension", "activation", "setting", "profile", "inline",
           "selection", "focus", "initial", "commands", "changed", "content",
           "exclusion", "save", "disk"}

# Ask AppKit to focus only the launched VS Code PID. No application scripting,
# Accessibility permissions, global shortcuts or changes to keyboard sources.
FOCUS = """
function run(argv) {
    ObjC.import('AppKit')
    const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(argv[0]))
    if (ObjC.unwrap(app.bundleIdentifier) === 'com.microsoft.VSCode') {
        app.activateWithOptions(3)
    }
}
"""


def report(observed, status, attempts):
    # No raw editor output, filenames or unexpected stage strings in CI.
    completed = 0
    for actual, expected in zip(observed, STAGES):
        if actual != expected:
            break
        completed += 1
    reason = "none"
    if status is None:
        reason = "timeout"
    elif observed != STAGES:
        last = observed[-1] if observed else ""
        reason = last[7:] if last.startswith("failed-") and last[7:] in REASONS else "incomplete"
    elif status != 0:
        reason = "exit"
    print(json.dumps({"editor_stages_passed": completed, "required": len(STAGES),
                      "next": STAGES[completed] if completed < len(STAGES) else "shutdown",
                      "focus_requests": attempts, "failure": reason}))
    return reason == "none"


def handshake(address):
    # Check the actual transport and expected repeat fallback before starting
    # Electron. Use a separate scope from all real provider requests.
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(1)
            client.connect(str(address))
            client.sendall(json.dumps(dict(op="complete", scope="preflight", language="rust",
                                           prefix="let counter = 42;\nlet coun")).encode() + b"\n")
            with client.makefile("rb") as reply:
                return json.loads(reply.readline(65536)) == "ter = 42;"
    except (OSError, ValueError):
        return False


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)


def launch(command, home, quiet):
    attempts, next_request = 0, 0
    deadline = time.monotonic() + 120
    with subprocess.Popen(command, **quiet) as host:
        try:
            while host.poll() is None and time.monotonic() < deadline:
                if (attempts < 6 and time.monotonic() >= next_request
                        and (home / "needs-focus").is_file()):
                    attempts += 1
                    try:
                        subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e",
                                        FOCUS, str(host.pid)], timeout=3, **quiet)
                    except subprocess.TimeoutExpired:
                        pass
                    next_request = time.monotonic() + 1
                time.sleep(.2)
            status = host.poll()
        finally:
            stop(host)
    stages = home / "stages"
    observed = stages.read_text().splitlines() if stages.exists() else []
    if not report(observed, status, attempts):
        raise SystemExit("Editor integration did not complete")


def run(work, editor):
    home = work / "state"
    home.mkdir(mode=0o700)
    profile = work / "profile"
    settings = profile / "User/settings.json"
    settings.parent.mkdir(parents=True)
    settings.write_text(json.dumps({
        "telemetry.telemetryLevel": "off",
        "update.mode": "none",
        "extensions.autoUpdate": False,
        "extensions.autoCheckUpdates": False,
        "chat.disableAIFeatures": True,
        "editor.inlineSuggest.enabled": True,
        "editor.wordBasedSuggestions": "off",
        "editor.quickSuggestions": False,
        "workbench.startupEditor": "none",
        "tsugu.enabled": True,
    }))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("TSUGU_", "VSCODE_", "ELECTRON_", "NODE_OPTIONS"))}
    env["TSUGU_HOME"] = str(home)
    quiet = dict(env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with subprocess.Popen([ROOT / "target/release/tsugud"], **quiet) as daemon:
        try:
            for _ in range(100):
                if daemon.poll() is not None:
                    raise SystemExit("Disposable daemon exited early")
                if (home / "tsugu.sock").is_socket() and handshake(home / "tsugu.sock"):
                    break
                time.sleep(.05)
            else:
                raise SystemExit("Synthetic daemon preflight failed")
            print("Disposable editor daemon preflight passed.", flush=True)
            launch([
                editor, "--new-window", "--disable-extensions", "--disable-updates",
                "--disable-telemetry", "--skip-welcome", "--skip-release-notes",
                "--user-data-dir=" + str(profile), "--extensions-dir=" + str(work / "extensions"),
                "--extensionDevelopmentPath=" + str(ROOT / "frontends/vscode"),
                "--extensionTestsPath=" + str(ROOT / "tests/desktop/extension.cjs"),
            ], home, quiet)
        finally:
            stop(daemon)


if __name__ == "__main__":
    if (sys.platform != "darwin" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("CI") != "true"):
        sys.exit("Requires an isolated hosted macOS runner")
    if len(sys.argv) != 2:
        sys.exit("Expected the VS Code executable")
    try:
        # A short private directory fits the Darwin Unix socket limit.
        with tempfile.TemporaryDirectory(prefix="tsugu-", dir="/var/tmp") as tmp:
            run(Path(tmp).resolve(), sys.argv[1])
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Editor launch or result collection failed.")
