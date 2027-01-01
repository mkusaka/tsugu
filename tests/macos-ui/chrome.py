"""Run the shared local HTML/IME assertions in an isolated desktop Chrome.

Use chrome.py --preflight anywhere, chrome.py --probe on an empty hosted
login or select_source --run python3 tests/macos-ui/chrome.py for real IMK.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import uuid

import runner

CHROME = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
BUNDLE = "com.google.Chrome"


def require(ok, reason):
    if not ok:
        raise SystemExit("Chrome trial incomplete. " + reason)


def generate(work, editable=False):
    marker = "TsuguTrial" + uuid.uuid4().hex[:12]
    project = runner.generate(work, marker, "Safari")
    source = work / "TextEditTests.swift"
    # Share Safari's exact AX, DOM and composition assertions, but restrict
    # Chrome to element-scoped XCTest input. No global CGEvent posting.
    original = source.read_text()
    host, split, helpers = original.partition("import CoreGraphics")
    diagnostic = "private let firstUsePrompt"
    require(split and diagnostic in helpers and "class SafariTests:" in host, "Unexpected UI harness.")
    swift = host.replace("com.apple.Safari", BUNDLE).replace("Safari", "Chrome").replace("safari", "chrome")
    swift = swift.replace("""if !letterKey(value, modifiers, app) {
                editor.typeKey(value, modifierFlags: modifiers)
            }""", "editor.typeKey(value, modifierFlags: modifiers)")
    swift = re.sub(r"if !physical\(\d+, \[\], app\) \{ (editor\.typeKey\([^\n]+\)) \}", r"\1", swift)
    swift += diagnostic + helpers.split(diagnostic, 1)[1]
    require(all(word not in swift for word in ("CGEvent", "CGPreflight", "physical(", "letterKey(",
                                                "com.apple.Safari", "SCRATCH_DOCUMENT_ID")),
            "Unexpected keyboard routing.")
    require(all(word in swift for word in (marker, "class ChromeTests:", "window.webViews.textViews",
                                            'check("composing", "にほんご")', 'check("standard", "日本語")',
                                            'check("both", "日本語書く")', 'check("digit", "7")',
                                            f'XCUIApplication(bundleIdentifier: "{BUNDLE}")')),
            "Missing Chrome assertions.")
    source.write_text(swift)
    html = (runner.HERE / "fixture.html").read_text()
    require(all(x in html for x in ("default-src 'none'", "form-action 'none'", "base-uri 'none'",
                                    'aria-label="SCRATCH_DOCUMENT_ID"')), "Unexpected web fixture.")
    if editable:
        # Keep the original aria label, random title, focus guard and
        # composition listeners. No other field can satisfy the AX lookup.
        html, changed = re.subn(r"<textarea [^>]*></textarea>", (
            '<div id="SCRATCH_DOCUMENT_ID" aria-label="SCRATCH_DOCUMENT_ID" '
            'role="textbox" aria-multiline="true" contenteditable="true" '
            'spellcheck="false" autocorrect="off" autocapitalize="off" autofocus></div>'
        ), html)
        require(changed == 1 and "field.value" in html, "Missing textarea template.")
        html = html.replace("field.value", "field.innerText")
    document = work / (marker + ".html")
    document.write_text(html.replace("SCRATCH_DOCUMENT_ID", marker))
    return project, document


def launch_args(work, document):
    profile = work / "profile"
    profile.mkdir(mode=0o700)
    return [str(CHROME), f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check",
            "--disable-background-networking", "--disable-component-update", "--disable-default-apps",
            "--disable-extensions", "--disable-sync", "--force-renderer-accessibility", "--new-window",
            document.as_uri()]


@contextmanager
def browser(work, document):
    require(CHROME.is_file(), "Google Chrome is not installed.")
    # Never attach to a pre-existing process, even with a fresh profile.
    check = subprocess.run(["pgrep", "-x", "Google Chrome"], capture_output=True, timeout=5)
    require(check.returncode == 1, "Expected a clean Chrome login.")
    with subprocess.Popen(launch_args(work, document), stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as child:
        try:
            time.sleep(2)
            require(child.poll() is None, "Chrome exited during startup.")
            yield
            require(child.poll() is None, "Chrome exited during testing.")
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait(timeout=5)


def trial(work, probe, editable=False):
    project, document = generate(work, editable)
    result = work / "Trial.xcresult"
    command = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
               "-destination", "platform=macOS", "-derivedDataPath", str(work / "Derived"),
               "-parallel-testing-enabled", "NO"]
    if probe:
        command.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE")

    def execute(action, extra, timeout):
        print("Chrome XCTest", action, flush=True)
        output = subprocess.run([*command, *extra, action], stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
        if output.returncode:
            # Never echo AX data, user paths, compiler source or process output.
            reason = runner.diagnostic(output.stdout.decode(errors="replace"))
            raise SystemExit(f"Chrome {action} exited {output.returncode}. {reason}")

    execute("build-for-testing", [], 120)
    with browser(work, document):
        execute("test-without-building", ["-resultBundlePath", str(result)], 280)
    summary = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary",
                              "--path", str(result)], capture_output=True, timeout=30)
    require(summary.returncode == 0, "Could not inspect the XCTest result.")
    counts = json.loads(summary.stdout)
    require(isinstance(counts, dict) and
            all(type(counts.get(k)) is int and counts[k] == n for k, n in
                [("passedTests", 1), ("failedTests", 0), ("skippedTests", 0)]),
            "Expected exactly one passing test and no skipped or failed tests.")
    field = "contenteditable" if editable else "textarea"
    if probe:
        print(f"Chrome local {field} and digit probe passed. IME untested.")
    else:
        print(f"Chrome verified composition, standard conversion and SKK in the local {field}.")


def main(args):
    if args == ["--preflight"]:
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            _, document = generate(work)
            command = launch_args(work, document)
            require(command[-1].startswith("file:///") and document.stem in document.read_text(),
                    "Expected the synthetic local document.")
        print("Chrome harness generation passed.")
        return
    require(args in ([], ["--probe"], ["--editable"], ["--editable", "--probe"]), "Unexpected arguments.")
    require(sys.platform == "darwin" and os.getuid() != 0 and os.getenv("RUNNER_TEMP")
            and all(os.getenv(k) == v for k, v in dict(CI="true", GITHUB_ACTIONS="true",
                    RUNNER_ENVIRONMENT="github-hosted", RUNNER_OS="macOS").items()),
            "Requires a disposable GitHub-hosted macOS runner.")
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"], prefix="chrome-ui-") as directory:
        trial(Path(directory), "--probe" in args, "--editable" in args)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Chrome trial setup, execution or result verification failed.")
