"""Isolated IMK trial. Run prepare before registration, run after enablement.

The IME reads its allowlist on startup. Only a new disposable GitHub-hosted
profile may opt in. The local relay accepts only synthetic InputTab requests.
"""
from collections import Counter
from contextlib import contextmanager
import json
import os
from pathlib import Path
import plistlib
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
UI = ROOT / "tests/macos-ui"
BUNDLE = "org.tsugu.tests.InputTab"
SAMPLES = {"日本語": ("。", "で書く"), "hi": (".", " there"), "書く": ("。", "✍️練習")}
# Each remainder must come from continuing the original seed. Never train
# the daemon with a second example for the partial insertion.
REPLIES = {**SAMPLES, "日本語で": ("。", "書く"), "hi ": (".", "there"), "書く✍️": ("。", "練習")}
STAGES = ["tab-conversion", "tab-committed", "preview-japanese", "tab-japanese",
          "tab-conversion", "tab-committed", "preview-before-partial", "tab-partial",
          "preview-remainder", "tab-remainder",
          "tab-prefix", "preview-english", "tab-english", "tab-prefix",
          "preview-before-edit", "tab-stale", "tab-fallback",
          "tab-prefix", "preview-before-return", "tab-return",
          "tab-prefix", "preview-before-escape", "tab-escape",
          "tab-after-escape", "tab-dismissal",
          "tab-prefix", "preview-before-expiry", "tab-expiry",
          "tab-after-expiry", "tab-expiry-fallback",
          "tab-prefix", "preview-before-suffix-edit", "tab-stale-suffix",
          "tab-suffix-fallback",
          "tab-prefix", "preview-english-partial", "tab-english-partial",
          "preview-english-remainder", "tab-english-remainder",
          "tab-skk-conversion", "tab-skk-committed", "preview-skk-partial", "tab-skk-partial",
          "preview-skk-remainder", "tab-skk-remainder"]

# Bound the child inside select_source --run. Killing the outer TIS helper
# would orphan the test host and prevent restoration of the old keyboard.
HOST_DRIVER = """
import subprocess, sys
try:
    result = subprocess.run(sys.argv[2:], timeout=float(sys.argv[1]), stdin=subprocess.DEVNULL)
except subprocess.TimeoutExpired:
    print("INPUT_HOST timeout", flush=True)
    sys.exit(124)
sys.exit(0 if result.returncode == 0 else 1)
"""


def require(ok, reason):
    if not ok:
        raise SystemExit("InputTab failed " + reason)


def source():
    harness = (UI / "InputHost.swift").read_text()
    before, header, body = harness.partition("\nfunc check(")
    check, boundary, _ = body.partition("\n}\n")
    prefix = before + header + check + boundary
    original = "let editor = NSTextView("
    require(boundary and prefix.count(original) == 1
            and prefix.count("window.sendEvent(event)") == 1
            and "window.firstResponder === editor" in prefix and "app.keyWindow === window" in prefix
            and "editor.window === window" in prefix and "app.modalWindow == nil" in prefix
            and "CGEvent" not in prefix and ".post(" not in prefix,
            "host-contract")
    return prefix.replace(original, "let editor = TabView(") + (UI / "InputTab.swift").read_text()


def query(address, message):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(address))
        client.sendall(json.dumps(message).encode() + b"\n")
        with client.makefile("rb") as reader:
            return json.loads(reader.readline(65536))


def allowed(message):
    if not isinstance(message, dict):
        return False
    prefix, suffix = message.get("prefix"), message.get("suffix")
    return (message.get("scope") == BUNDLE and message.get("language") == "text"
            and message.get("op") == "complete" and isinstance(prefix, str)
            and (prefix, suffix) in (("日本語", "。"), ("日本語で", "。"), ("日本語で書く", "。"),
                                     ("書く", "。"), ("書く✍️", "。"), ("書く✍️練習", "。"),
                                     ("h", "."), ("hi", "."), ("hi ", "."), ("hi there", "."))
            and all(not value for field, value in message.items()
                    if field not in ("scope", "language", "op", "prefix", "suffix")))


def serve(listener, upstream, stop, stats):
    while not stop.is_set():
        try:
            client, _ = listener.accept()
        except socket.timeout:
            continue
        try:
            with client:
                client.settimeout(1)
                with client.makefile("rb") as reader:
                    message = json.loads(reader.readline(65536))
                if not allowed(message):
                    stats["unexpected"] += 1
                    continue
                answer = query(upstream, message)
                prefix = message["prefix"]
                expected = REPLIES.get(prefix, ("", ""))[1]
                if answer != expected:
                    stats["unexpected"] += 1
                    continue
                client.sendall(json.dumps(answer).encode() + b"\n")
                if prefix in REPLIES:
                    stats["ja" if message["suffix"] == "。" else "en"] += 1
        except (OSError, ValueError):
            stats["transport"] += 1


@contextmanager
def daemon(work):
    binary = Path.home() / "Library/Input Methods/Tsugu.app/Contents/MacOS/tsugud"
    env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
    env["TSUGU_HOME"] = str(work)
    address = work / "tsugu.sock"
    with subprocess.Popen([binary], env=env, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as child:
        try:
            for _ in range(150):
                require(child.poll() is None, "daemon-exit")
                if address.is_socket():
                    try:
                        query(address, dict(op="status", scope=BUNDLE, language="text"))
                        break
                    except ConnectionRefusedError:
                        pass
                time.sleep(.05)
            else:
                raise SystemExit("InputTab daemon startup timed out")
            for prefix, (suffix, answer) in SAMPLES.items():
                seed = dict(scope=BUNDLE, language="text", prefix=prefix, op="learn",
                            value=answer + suffix)
                require(query(address, seed) == "", "seed")
            for prefix, (suffix, answer) in REPLIES.items():
                test = dict(scope=BUNDLE, language="text", prefix=prefix, suffix=suffix, op="complete")
                require(query(address, test) == answer, "seed-verify")
                test["scope"] = "org.tsugu.tests.Excluded"
                require(query(address, test) == "", "isolation")
            yield address
            require(child.poll() is None, "daemon-exit")
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    child.kill()


def compiler_failure(output):
    # File paths and source snippets are never part of the evidence.
    hit = re.search(rb"main\.swift:(\d{1,6}):(\d{1,6}): error: ([^\n]+)", output)
    if not hit:
        return "compile"
    line, column, message = hit.groups()
    categories = (("override", b"override"), ("actor", b"actor"), ("missing-api", b"no member"),
                  ("availability", b"available"), ("type", b"cannot convert"), ("name", b"scope"))
    reason = next((tag for tag, token in categories if token in message), "other")
    return f"compile-{reason}-line-{int(line)}-column-{int(column)}"


def host_failure(output):
    reasons = {"environment", "context", "source", "focus", "changed-source", "event",
               "reset-mark", "old-preview", "tab-caret", "tab-skk-range", "tab-id", "tab-not-consumed",
               "tab-not-returned", "return-not-returned", "escape-not-cancelled",
               "old-expiry", "expiry-not-returned", "suffix-not-returned"}
    reasons.update(f"{stage}-{suffix}" for stage in STAGES
                   for suffix in ("content", "mark", "missing", "consume"))
    for line in output.decode(errors="replace").splitlines():
        if line.startswith("INPUT_HOST failed "):
            reason = line.removeprefix("INPUT_HOST failed ")
            if reason in reasons:
                return reason
    return "host-or-restoration"


def build(work):
    contents = work / "InputTab.app/Contents"
    binary = contents / "MacOS/InputTab"
    binary.parent.mkdir(parents=True)
    info = dict(CFBundleExecutable="InputTab", CFBundleIdentifier=BUNDLE, CFBundlePackageType="APPL")
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    swift = work / "main.swift"
    swift.write_text(source())
    for stage, cmd in [("compile", ["xcrun", "swiftc", swift, "-o", binary]),
                       ("sign", ["codesign", "--force", "--sign", "-", contents.parent]),
                       ("verify", ["codesign", "--verify", "--strict", contents.parent])]:
        status = subprocess.run(cmd, capture_output=True, timeout=90)
        if status.returncode:
            reason = compiler_failure(status.stderr) if stage == "compile" else stage
            raise SystemExit("InputTab failed " + reason)
    return binary


def trial(home):
    require(subprocess.run([ROOT / "target/debug/xtask", "doctor"], capture_output=True,
                           timeout=20).returncode == 0, "bundle")
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="input-tab-") as temp:
        work = Path(temp)
        binary = build(work)
        stats = Counter()
        stop = threading.Event()
        with daemon(work) as address, socket.socket(socket.AF_UNIX) as listener:
            sock = home / "tsugu.sock"
            listener.bind(str(sock))
            try:
                listener.listen(4)
                listener.settimeout(.1)
                worker = threading.Thread(target=serve, args=(listener, address, stop, stats))
                worker.start()
                try:
                    proc = subprocess.run([ROOT / "target/debug/examples/select_source",
                                           "--run", sys.executable, "-I", "-c", HOST_DRIVER, "55", binary],
                                          capture_output=True)
                finally:
                    stop.set()
                    worker.join(5)
                require(not worker.is_alive(), "relay-timeout")
            finally:
                sock.unlink(missing_ok=True)
        require(b"INPUT_HOST timeout" not in proc.stdout.splitlines(), "host-timeout")
        observed = [line.removeprefix("INPUT_HOST passed ") for line in
                    proc.stdout.decode(errors="replace").splitlines() if line.startswith("INPUT_HOST passed ")]
        completed = 0
        for actual, expected in zip(observed, STAGES):
            if actual != expected:
                break
            completed += 1
        print(json.dumps(dict(stages=completed, required=len(STAGES),
                              next=STAGES[completed] if completed < len(STAGES) else "restore",
                              japanese=stats["ja"], english=stats["en"], errors=stats["transport"],
                              unexpected=stats["unexpected"])), flush=True)
        require(proc.returncode == 0 and observed == STAGES, host_failure(proc.stdout))
        require(stats == Counter(ja=5, en=8), "synthetic-replies")


def main():
    if sys.argv[1:] == ["--preflight"]:
        require(compiler_failure(b"/private/main.swift:8:2: error: no member private")
                == "compile-missing-api-line-8-column-2", "compiler-diagnostic")
        require(host_failure(b"INPUT_HOST failed preview-before-edit-missing\n")
                == "preview-before-edit-missing"
                and host_failure(b"INPUT_HOST failed source/private") == "host-or-restoration",
                "host-diagnostic")
        swift = source()
        require("class TabView:" in swift and "tab-preview" in swift, "swift-harness")
        stages = [stage for stage in STAGES if stage.startswith("preview-")]
        require(re.findall(r'requirePreview\("([^"]+)"\)', swift) == stages
                and swift.index('requirePreview("preview-before-edit")') <
                swift.index("editor.textStorage?.replaceCharacters")
                and swift.index('requirePreview("preview-before-suffix-edit")') <
                swift.index('NSRange(location: 2, length: 1), with: "!")') <
                swift.index('check("tab-stale-suffix", "hi!", marked: false)'), "preview-checkpoints")
        timed = subprocess.run([sys.executable, "-I", "-c", HOST_DRIVER, "0.1",
                                sys.executable, "-I", "-c", "import time; time.sleep(2)"],
                               capture_output=True, timeout=5)
        require(timed.returncode == 124 and timed.stdout.strip() == b"INPUT_HOST timeout",
                "host-timeout-propagation")
        for key, (suffix, _) in REPLIES.items():
            probe = dict(scope=BUNDLE, language="text", op="complete", prefix=key, suffix=suffix)
            require(allowed(probe) and not allowed(dict(probe, suffix="!")), "fixture-pair")
        valid = dict(scope=BUNDLE, language="text", op="complete", prefix="hi", suffix=".")
        require(allowed(valid) and all(not allowed(dict(valid, **change)) for change in
                [dict(scope="other"), dict(prefix="other"), dict(op="learn"),
                 dict(prefix="hi  "), dict(prefix="書く✍", suffix="。"),
                 dict(suffix=""), dict(context="extra"), dict(language="rust")]), "relay-filter")
        print("InputTab harness and synthetic request filter passed.")
        return
    require(sys.platform == "darwin" and os.getuid() != 0 and os.getenv("RUNNER_TEMP")
            and all(os.getenv(k) == v for k, v in dict(CI="true", GITHUB_ACTIONS="true",
                    RUNNER_ENVIRONMENT="github-hosted", RUNNER_OS="macOS").items()),
            "isolated-runner-required")
    home = Path.home() / ".tsugu"
    policy = home / "completion.allow"
    stamp = Path(os.environ["RUNNER_TEMP"]) / "tsugu-tab-created"
    if sys.argv[1:] == ["prepare"]:
        require(not os.path.lexists(home) and not os.path.lexists(stamp), "existing-profile")
        home.mkdir(mode=0o700)
        with policy.open("x") as file:
            file.write(BUNDLE + "\n")
        policy.chmod(0o600)
        with stamp.open("x") as file:
            file.write(str(home.stat().st_ino))
        print("Prepared isolated InputTab policy.")
        return
    require(sys.argv[1:] == ["run"], "expected-prepare-or-run")
    require(not home.is_symlink() and not stamp.is_symlink() and not policy.is_symlink()
            and stamp.read_text() == str(home.stat().st_ino)
            and set(home.iterdir()) == {policy} and policy.read_text() == BUNDLE + "\n",
            "unexpected-profile")
    try:
        trial(home)
    finally:
        policy.unlink()
        home.rmdir()
        stamp.unlink()


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("InputTab local setup or transport failed.")
