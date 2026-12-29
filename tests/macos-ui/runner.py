"""Create a throwaway XCTest project. Only synthetic stage identifiers leave the VM."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid

HERE = Path(__file__).resolve().parent


def generate(work, title):
    project = work / "TextEditTests.xcodeproj"
    schemes = project / "xcshareddata" / "xcschemes"
    schemes.mkdir(parents=True)
    shutil.copyfile(HERE / "project.pbxproj", project / "project.pbxproj")
    shutil.copyfile(HERE / "TextEditTests.xcscheme", schemes / "TextEditTests.xcscheme")
    source = (HERE / "TextEditTests.swift").read_text(encoding="utf-8")
    (work / "TextEditTests.swift").write_text(
        source.replace("SCRATCH_DOCUMENT_ID", title), encoding="utf-8")
    return project


def diagnostic(log):
    markers = re.findall(r"TSUGU_UI ([a-z-]+)", log)
    if markers:
        return markers[-1]
    swift = re.search(r"TextEditTests\.swift:(\d+):(\d+): error: ([^\n]+)", log)
    if swift:
        line, column, message = swift.groups()
        safe = re.sub(r"\S*/\S*", "<path>", message)
        return f"Swift line {line}, column {column} — {safe[:160]}"
    for fragment, label in [
        ("not authorized", "UI automation authorization denied"),
        ("not permitted", "UI automation permission unavailable"),
        ("accessibility", "Accessibility unavailable"),
        ("failed to synthesize", "XCTest failed to synthesize a physical key"),
        ("keyboard focus", "TextEdit lost keyboard focus"),
        ("no target application", "XCTest could not identify the target application"),
        ("code signing", "test runner signing failed"),
        ("failed to launch", "test runner or application launch failed"),
        ("unable to find a destination", "macOS destination unavailable"),
        ("failed to load project", "Xcode project load failed"),
        ("testing failed", "test session failed"),
    ]:
        if fragment in log.lower():
            return label
    return "XCTest did not report a verifiable result"


def run():
    if (sys.platform != "darwin" or os.getenv("GITHUB_ACTIONS") != "true"
            or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("RUNNER_OS") != "macOS" or not os.getenv("RUNNER_TEMP")):
        raise SystemExit("This trial requires a disposable GitHub-hosted macOS runner.")
    if subprocess.run(["pgrep", "-x", "TextEdit"], capture_output=True).returncode != 1:
        raise SystemExit("TextEdit must be closed before the trial.")
    work = Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"], prefix="tsugu-ui-"))
    title = "TsuguTrial" + uuid.uuid4().hex[:12]
    project = generate(work, title)
    document = work / (title + ".txt")
    document.touch(exist_ok=False)
    result = work / "Trial.xcresult"
    command = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
               "-destination", "platform=macOS", "-derivedDataPath", str(work / "Derived"),
               "-parallel-testing-enabled", "NO"]
    for action in ("build-for-testing", "test-without-building"):
        print(f"TextEdit XCTest {action}", flush=True)
        args = command.copy()
        if action == "test-without-building":
            opened = subprocess.run(["open", "-b", "com.apple.TextEdit", str(document)],
                                    capture_output=True, timeout=15)
            if opened.returncode:
                raise SystemExit("TextEdit could not open the blank fixture.")
            args.extend(["-resultBundlePath", str(result)])
        log = work / (action + ".log")
        with log.open("wb") as output:
            status = subprocess.run([*args, action], stdout=output, stderr=subprocess.STDOUT,
                                    timeout=180)
        if status.returncode:
            raise SystemExit(f"{action} exited {status.returncode}. "
                             + diagnostic(log.read_text(errors="replace")))
    summary = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary",
                              "--path", str(result)], capture_output=True, timeout=30)
    if summary.returncode:
        raise SystemExit("Unable to verify the XCTest result bundle.")
    counts = json.loads(summary.stdout)
    if (counts.get("passedTests"), counts.get("failedTests"), counts.get("skippedTests")) != (1, 0, 0):
        raise SystemExit("Expected one passing XCTest with no failed or skipped tests.")
    print("TextEdit XCTest passed. Standard conversion, cancellation, middle edit and SKK verified.")


if __name__ == "__main__":
    try:
        run()
    except subprocess.TimeoutExpired:
        raise SystemExit("TextEdit XCTest timed out. Check runner UI availability and permissions.")
    except (OSError, ValueError) as error:
        raise SystemExit(f"TextEdit XCTest setup or result error ({type(error).__name__}).")
