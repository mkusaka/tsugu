"""Disposable macOS Terminal trial. No commands entered, prompts or clicks.

Run python3 tests/desktop/terminal_ime.py --preflight offline.
On a clean hosted login use --probe for a digit control, or
target/debug/examples/select_source --run python3 tests/desktop/terminal_ime.py
for the IME. Only the one-use reader may receive test keystrokes.
"""
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
UI = ROOT / "tests/macos-ui"
sys.path.insert(0, str(UI))
import runner


def require(ok, reason):
    if not ok:
        raise SystemExit("Terminal trial incomplete. " + reason)


def wait(file, seconds):
    deadline = time.monotonic() + seconds
    while not file.is_file():
        if time.monotonic() >= deadline:
            return False
        time.sleep(.04)
    return True


def compile_reader(work):
    lock = (ROOT / "Cargo.lock").read_text()
    version = re.search(r'\nname = "libc"\nversion = "(\d+\.\d+\.\d+)"', lock)
    require(version, "Missing pinned libc.")
    (work / "Cargo.toml").write_text(
        '[package]\nname="tsugu-reader"\nversion="0.0.0"\nedition="2021"\n'
        f'[dependencies]\nlibc="={version.group(1)}"\n[workspace]\n')
    (work / "src").mkdir()
    shutil.copyfile(Path(__file__).with_name("terminal_reader.rs"), work / "src/main.rs")
    status = subprocess.run(["cargo", "build", "--offline", "--target-dir", "out"], cwd=work,
                            timeout=60, capture_output=True)
    require(status.returncode == 0, "Offline reader build failed.")
    return work / "out/debug/tsugu-reader"


def fixture(parent, binary, digit):
    work = parent / ("TsuguTrial" + uuid.uuid4().hex[:12])
    work.mkdir(mode=0o700)
    (work / "mode").write_text("digit" if digit else "conversion")
    target = work / (work.name + ".command")
    shutil.copyfile(binary, target)
    target.chmod(0o700)
    return target


def generate(work, digit):
    project = runner.generate(work, work.name, "Terminal")
    swift = (UI / "TerminalTests.swift").read_text().replace("SCRATCH_DOCUMENT_ID", work.name)
    require(all(token not in swift for token in ("CGEvent", ".click(", ".return,", ".typeText(",
                                                   "app.typeKey(", "window.typeKey(")),
            "Unexpected keyboard access.")
    (work / "TextEditTests.swift").write_text(swift)
    command = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
               "-destination", "platform=macOS", "-derivedDataPath", str(work / "Derived"),
               "-parallel-testing-enabled", "NO"]
    if digit:
        command.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE")
    return command


def xcode(command, action, timeout):
    status = subprocess.run([*command, action], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=timeout)
    if status.returncode:
        raise SystemExit(f"Terminal {action} failed. " +
                         runner.diagnostic(status.stdout.decode(errors="replace")))


def trial(target, digit):
    work = target.parent
    args = generate(work, digit)
    for command in [["codesign", "--force", "--sign", "-", "--identifier",
                     "org.tsugu.tests." + work.name, str(target)],
                    ["codesign", "--verify", "--strict", str(target)]]:
        require(subprocess.run(command, capture_output=True, timeout=20).returncode == 0,
                "Reader signature failure.")
    xcode(args, "build-for-testing", 120)
    require(subprocess.run(["pgrep", "-x", "Terminal"], capture_output=True, timeout=5).returncode == 1,
            "Terminal must not already be running.")
    # Launch the signed binary itself. Never launch a shell script, type a
    # path or send application-level keys. A warning means no ready marker.
    launch = subprocess.run(["open", "-b", "com.apple.Terminal", str(target)],
                            capture_output=True, timeout=10)
    require(launch.returncode == 0, "Reader could not be opened.")
    result = work / "Trial.xcresult"
    try:
        require(wait(work / "ready", 18), "No foreground reader. Check for a blocked launch.")
        xcode(args + ["-resultBundlePath", str(result)], "test-without-building", 90)
    finally:
        (work / "stop").touch()
        if (work / "ready").exists():
            wait(work / "stopped", 4)
    require((work / "verified").exists() and (work / "stopped").exists(),
            "Reader did not confirm exact bytes and key count.")
    summary = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary",
                              "--path", str(result)], timeout=20, capture_output=True)
    require(summary.returncode == 0, "Missing result.")
    counts = json.loads(summary.stdout)
    require(isinstance(counts, dict) and all(type(counts.get(k)) is int and counts[k] == n
            for k, n in [("passedTests", 1), ("failedTests", 0), ("skippedTests", 0)]),
            "Expected one passing XCTest.")
    print("Terminal digit control passed. IME untested." if digit else
          "Terminal received the exact UTF-8 Japanese conversion in the isolated reader.")


def read_banner(fd, name):
    # Real Terminal consumes the OSC title and marker. The PTY master must
    # do the same here. Darwin waits for the output queue to drain when
    # tcsetattr(TCSAFLUSH) restores the reader's previous terminal settings.
    pending = f"\x1b]0;{name}\x07\r\nReader-{name}\r\n".encode("ascii")
    deadline = time.monotonic() + 2
    while pending:
        remaining = deadline - time.monotonic()
        require(remaining > 0 and select.select([fd], [], [], remaining)[0],
                "Simulated terminal did not receive the reader banner.")
        data = os.read(fd, len(pending))
        require(data and pending.startswith(data), "Unexpected simulated reader banner.")
        pending = pending[len(data):]


def simulate(target, keys, payload, expected, trailing=b""):
    # Private pseudo-terminal, no shell, no live application or real keys.
    root = target.parent
    child, fd = pty.fork()
    if not child:
        os.execl(target, str(target))
    try:
        require(wait(root / "ready", 3), "No simulated foreground TTY.")
        read_banner(fd, root.name)
        for key in range(keys):
            (root / f"request-{key}").touch()
            require(wait(root / f"ack-{key}", 1), "Missing reader acknowledgement.")
        os.write(fd, payload)
        time.sleep(.15)
        (root / "stop").touch()
        if trailing:
            # Simulate an additional byte in flight as XCTest exits.
            os.write(fd, trailing)
        require(wait(root / "stopped", 2), "Reader did not stop.")
        require((root / "verified").exists() == expected, "Wrong verification outcome.")
    finally:
        os.close(fd)
        if not os.waitpid(child, os.WNOHANG)[0]:
            try:
                os.kill(child, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(child, 0)


def main():
    preflight = sys.argv[1:] == ["--preflight"]
    if not preflight:
        require(sys.argv[1:] in ([], ["--probe"]) and sys.platform == "darwin" and os.getuid() != 0
                and os.getenv("RUNNER_TEMP") and all(os.getenv(k) == v for k, v in
                dict(CI="true", GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                     RUNNER_OS="macOS").items()), "Disposable hosted macOS login required.")
    with tempfile.TemporaryDirectory() as tmp:
        parent = Path(tmp).resolve()
        binary = compile_reader(parent)
        if preflight:
            for digit, count, data, expected in [
                (True, 1, b"7", True), (True, 1, b"77", False),
                (False, 10, "日本語".encode(), True), (False, 10, b"nihongo a", False),
                (False, 10, "日本語\n".encode(), False), (False, 1, "日本語".encode(), False),
            ]:
                target = fixture(parent, binary, digit)
                generate(target.parent, digit)
                simulate(target, count, data, expected)
            simulate(fixture(parent, binary, True), 1, b"7", False, trailing=b"8")
            print("Terminal harness and seven local PTY reader checks passed.")
        else:
            target = fixture(Path("/tmp"), binary, sys.argv[1:] == ["--probe"])
            try:
                trial(target, sys.argv[1:] == ["--probe"])
            finally:
                shutil.rmtree(target.parent)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Terminal setup or local result verification failed.")
