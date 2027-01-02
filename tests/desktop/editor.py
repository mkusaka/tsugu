"""Launch a real editor and daemon using only temporary synthetic documents."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

from observe import observe

ROOT = Path(__file__).resolve().parents[2]
STAGES = ["started", "activated", "configured", "committed-ready", "committed",
          "excluded-ready", "excluded", "reactivated-ready", "reactivated"]
REASONS = {"trust", "extension", "activation", "setting", "profile", "inline",
           "selection", "focus", "initial", "commands", "changed", "content",
           "exclusion", "save", "disk", "unchanged", "partial", "whitespace", "unexpected", "omitted-suffix",
           "peer-start", "peer-cancel", "peer-stale", "peer-offer", "peer-count", "acceptance",
           "word", "word-count", "word-refresh", "symbol-start",
           "dismiss-offer", "dismiss", "dismiss-refresh", "undo", "redo", "history-count",
           "suffix-offer", "suffix-edit", "suffix-stale", "suffix-refresh"}

# Ask AppKit to focus only the launched editor PID. No application scripting,
# Accessibility permissions, global shortcuts or changes to keyboard sources.
FOCUS = """
function run(argv) {
    ObjC.import('AppKit')
    const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(argv[0]))
    if (ObjC.unwrap(app.bundleIdentifier) === argv[1]) {
        app.activateWithOptions(3)
    }
}
"""


def report(observed, status, attempts, fim):
    extra = ["continued"] if fim else ["symbols", "revised", "word-revised", "race", "history"]
    stages = STAGES + [stage for case in extra for stage in (case + "-ready", case)]
    # No raw editor output, filenames or unexpected stage strings in CI.
    passed = assessed = 0
    failed = {}
    for actual, expected in zip(observed, stages):
        if actual == expected:
            passed += 1
        elif actual.startswith("failed-") and actual[7:] in REASONS:
            failed[expected] = actual[7:]
        else:
            break
        assessed += 1
    if status is None:
        reason = "timeout"
    elif failed:
        reason = next(iter(failed.values()))
    elif observed != stages:
        reason = "incomplete"
    elif status != 0:
        reason = "exit"
    else:
        reason = "none"
    print(json.dumps({"editor_stages_passed": passed, "required": len(stages),
                      "failed_stages": failed, "unassessed": len(stages) - assessed,
                      "next": stages[assessed] if assessed < len(stages) else "shutdown",
                      "focus_requests": attempts, "failure": reason}))
    return reason == "none"


def handshake(address, model, *, test_body=False):
    # Check the actual transport and expected repeat fallback before starting
    # Electron. Use a separate scope from all real provider requests.
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(6 if test_body else 1)
            client.connect(str(address))
            message = dict(op="status" if model else "complete", scope="preflight",
                           language="rust", prefix="let counter = 42;\nlet coun")
            if test_body:
                message.update(op="complete", prefix="fn add(a: i32, b: i32) -> i32 {\n    ",
                               suffix="\n}\n", symbols="")
            client.sendall(json.dumps(message).encode() + b"\n")
            with client.makefile("rb") as reply:
                answer = json.loads(reply.readline(65536))
                if test_body:
                    return answer == "a + b"
                return json.loads(answer)["completion"] is True if model else answer == "ter = 42;"
    except (OSError, ValueError, TypeError, KeyError):
        return False


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)


def launch(command, home, quiet, bundle):
    attempts, next_request = 0, 0
    deadline = time.monotonic() + (180 if (home / 'fim').is_file() else 120)
    with subprocess.Popen(command, **quiet) as host:
        try:
            while host.poll() is None and time.monotonic() < deadline:
                if (attempts < 6 and time.monotonic() >= next_request
                        and (home / "needs-focus").is_file()):
                    attempts += 1
                    try:
                        subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e",
                                        FOCUS, str(host.pid), bundle], timeout=3, **quiet)
                    except subprocess.TimeoutExpired:
                        pass
                    next_request = time.monotonic() + 1
                time.sleep(.2)
            status = host.poll()
        finally:
            stop(host)
    events = home / "provider-events"
    if events.is_file() and events.stat().st_size <= 4096:
        values = json.loads(events.read_bytes())
        keys = ("typed", "triggers", "commits", "selections", "documents", "windows",
                "editors", "config", "trigger_ms", "accepted", "words", "suffixEdits", "peers", "symbols", "cancelled",
                "peerOffers", "peerWins", "dismissed", "undos", "redos", "returned", "confirmed", "provider_ms")
        if isinstance(values, dict):
            print(json.dumps({"provider_events": {k: values[k] for k in keys
                  if type(values.get(k)) is int and 0 <= values[k] < 1000000}}), flush=True)
    stages = home / "stages"
    observed = stages.read_text().splitlines() if stages.exists() else []
    if not report(observed, status, attempts, (home / 'fim').is_file()):
        raise SystemExit("Editor integration did not complete")


def run(work, editor, model, bundle):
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
        "editor.trimAutoWhitespace": False,
        "files.trimTrailingWhitespace": False,
        "workbench.startupEditor": "none",
        "tsugu.enabled": True,
        "tsugu.symbols": not model,
        "tsugu.timeoutMs": 5000 if model else 1100,
    }))
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("TSUGU_", "VSCODE_", "ELECTRON_", "NODE_OPTIONS"))}
    env["TSUGU_HOME"] = str(home)
    quiet = dict(env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    service = env.copy()
    state = home
    if model:
        state = work / "service"
        state.mkdir(mode=0o700)
        service.update(TSUGU_HOME=str(state), TSUGU_MODEL=model, TSUGU_COMPLETION_MS="4500",
                       TSUGU_BACKEND="accelerate", TSUGU_PREPARE_MIB="384",
                       RAYON_NUM_THREADS="4")
        # Only the daemon receives the model path.
        (home / "fim").touch()
    with subprocess.Popen([ROOT / "target/release/tsugud"], **{**quiet, "env": service}) as daemon:
        try:
            for _ in range(900 if model else 100):
                if daemon.poll() is not None:
                    raise SystemExit("Disposable daemon exited early")
                if (state / "tsugu.sock").is_socket() and handshake(state / "tsugu.sock", model):
                    break
                time.sleep(.05)
            else:
                raise SystemExit("Synthetic daemon preflight failed")
            if model and not handshake(state / "tsugu.sock", model, test_body=True):
                raise SystemExit("Daemon could not fill the reference hole in the preflight scope.")
            print("Disposable editor daemon preflight passed.", flush=True)
            with observe(home, state):
                launch([
                    editor, "--new-window", "--disable-extensions", "--disable-updates",
                    "--disable-telemetry", "--skip-welcome", "--skip-release-notes",
                    "--user-data-dir=" + str(profile), "--extensions-dir=" + str(work / "extensions"),
                    "--extensionDevelopmentPath=" + str(ROOT / "frontends/vscode"),
                    "--extensionTestsPath=" + str(ROOT / "tests/desktop/extension.cjs"),
                ], home, quiet, bundle)
            if model:
                for file in ("example.rs", "second.rs", "partial.rs"):
                    source = (home / file).read_bytes()
                    if source != b"fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n":
                        sys.exit("FIM result differed from expected source.")
                    # Compile only an exact match. Never execute generated code.
                    subprocess.run(["rustc", "--crate-type=lib", "--emit=metadata",
                                    "-o", str(work / "add.rmeta"), "-"],
                                   input=source, check=True, timeout=25, env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                print("All three editor-accepted FIM bodies compiled.")
        finally:
            if model:
                print(json.dumps({"model_still_loaded": handshake(state / "tsugu.sock", model)}))
            stop(daemon)


if __name__ == "__main__":
    if (sys.platform != "darwin" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("CI") != "true"):
        sys.exit("Requires an isolated hosted macOS runner")
    if len(sys.argv) < 2 or sys.argv[2:] not in ([], ["--model"], ["--cursor"], ["--cursor", "--model"]):
        sys.exit("Expected the editor executable followed by optional --cursor and --model")
    try:
        # A short private directory fits the Darwin Unix socket limit.
        with tempfile.TemporaryDirectory(prefix="tsugu-", dir="/var/tmp") as tmp:
            fim = "--model" in sys.argv[2:]
            cursor = "--cursor" in sys.argv[2:]
            model = os.getenv("TSUGU_MODEL") if fim else None
            if fim and not model:
                sys.exit("Missing Qwen fixture.")
            run(Path(tmp).resolve(), sys.argv[1], model,
                "com.todesktop.230313mzl4w4u92" if cursor else "com.microsoft.VSCode")
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Editor launch or result collection failed.")
