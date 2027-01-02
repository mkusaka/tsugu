"""Create a throwaway XCTest project. Only synthetic stage identifiers leave the VM.

Use run.sh TextEdit --probe or run.sh Safari --probe on a fresh runner to
isolate physical typing and accessibility from input source registration.
Each host requires a clean window set, so run these in a separate job.
"""
from contextlib import contextmanager, nullcontext
import json
import select
import xml.etree.ElementTree as ET
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid

HERE = Path(__file__).resolve().parent


def generate(work, title, host="TextEdit", prior="", second=""):
    if second and (not prior or second in (title, prior) or not re.fullmatch(r"TsuguTrial[0-9a-f]{12}", second)):
        raise ValueError("Unexpected second marker.")
    if prior and (host != "TextEdit" or prior == title or not re.fullmatch(r"TsuguTrial[0-9a-f]{12}", prior)):
        raise ValueError("Unexpected trigger marker.")
    project = work / "TextEditTests.xcodeproj"
    schemes = project / "xcshareddata" / "xcschemes"
    schemes.mkdir(parents=True)
    shutil.copyfile(HERE / "project.pbxproj", project / "project.pbxproj")
    shutil.copyfile(HERE / "TextEditTests.xcscheme", schemes / "TextEditTests.xcscheme")
    source = (HERE / f"{host}Tests.swift").read_text(encoding="utf-8")
    if host != "Keyboard":
        source += "\n" + (HERE / "Physical.swift").read_text(encoding="utf-8").replace("SCRATCH_HOST", host)
    (work / "TextEditTests.swift").write_text(
        source.replace("SCRATCH_DOCUMENT_ID", title).replace("PRIOR_DOCUMENT_ID", prior)
        .replace("SECOND_DOCUMENT_ID", second), encoding="utf-8")
    return project


FIRST_USE = "settings-sheet-tsugu-input-enable-source-allow-deny"
FIRST_USE_MESSAGE = (f"{FIRST_USE}. Blocked by macOS first-use confirmation for Tsugu. "
                     "Review the input source prompt manually on a dedicated login. "
                     "No response was sent. IME acceptance remains unverified.")


def runtime_failure(log, host, *, probe, crashed):
    """Only the exact, isolated XCTest marker is an actionable first-use blocker."""
    markers = re.findall(r"TSUGU_UI ([^\s]+)", log)
    if (host in ("TextEdit", "Safari") and not probe and not crashed
            and markers and set(markers) == {FIRST_USE}
            and not any("error:" in line.lower() and f"TSUGU_UI {FIRST_USE}" not in line
                        for line in log.splitlines())):
        return FIRST_USE_MESSAGE
    # Preserve independent failure evidence even when a prompt also appeared.
    if FIRST_USE in markers:
        if crashed or len(set(markers)) > 1:
            return "Multiple failure signals. " + diagnostic(log.replace(f"TSUGU_UI {FIRST_USE}", ""))
        return "Unverified Settings interruption. Check independent test failures."
    result = diagnostic(log)
    return "Unverified Settings interruption." if result == FIRST_USE else result


def diagnostic(log, *, compiling=False):
    markers = re.findall(r"TSUGU_UI ([a-z-]+)", log)
    if markers:
        return markers[-1]
    swift = re.search(r"TextEditTests\.swift:(\d+):(\d+): error: ([^\n]+)", log)
    # Runtime XCTest errors can contain an AX hierarchy, including values,
    # in the same file:line:column format as Swift compiler diagnostics.
    if compiling and swift:
        line, column, message = swift.groups()
        safe = re.sub(r"\S*/\S*", "<path>", message)
        return f"Swift line {line}, column {column} — {safe[:160]}"
    for fragment, label in [
        ("not authorized", "UI automation authorization denied"),
        ("not permitted", "UI automation permission unavailable"),
        ("accessibility", "Accessibility unavailable"),
        ("failed to synthesize", "XCTest failed to synthesize a physical key"),
        ("keyboard focus", "Host lost keyboard focus"),
        ("not installed", "Target application not installed"),
        ("not registered", "Target application not registered"),
        ("unable to find application", "No matching application"),
        ("failed to get application", "Application lookup failed"),
        ("unable to get application", "Application lookup unavailable"),
        ("failed to get matching snapshots", "No matching snapshot"),
        ("failed to get snapshot", "Snapshot unavailable"),
        ("failed to determine", "UI state unavailable"),
        ("not hittable", "Target element not hittable"),
        ("not enabled", "Target element disabled"),
        ("not running", "Host stopped"),
        ("failed to load the test bundle", "Test bundle unavailable"),
        ("test crashed", "Test process stopped"),
        ("uncaught exception", "Unhandled XCTest exception"),
        ("failed to initialize", "XCTest initialization failed"),
        ("timed out", "XCTest operation timed out"),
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


def check_first_use():
    marker = f"TSUGU_UI {FIRST_USE}"
    for host in ("TextEdit", "Safari"):
        for log in (marker, f"error: {marker}\n{marker}\n** TEST FAILED **"):
            if runtime_failure(log, host, probe=False, crashed=False) != FIRST_USE_MESSAGE:
                raise ValueError("missed exact first-use confirmation")
        for log in ("", marker + "-credential-field", marker + "123", marker + "-extra",
                    marker.replace("-enable", ""), marker.replace("-deny", ""),
                    marker.replace("tsugu", "other"), "TSUGU_UI settings-sheet-unverified",
                    f"error: unrelated\n{marker}", f"TSUGU_UI host-interruption\n{marker}",
                    f"{marker}\nTSUGU_UI settings-alert"):
            if runtime_failure(log, host, probe=False, crashed=False) == FIRST_USE_MESSAGE:
                raise ValueError("ambiguous first-use classification")
    for host, probe, crash in [("Keyboard", False, False), ("Safari", True, False),
                               ("TextEdit", False, True)]:
        if runtime_failure(marker, host, probe=probe, crashed=crash) == FIRST_USE_MESSAGE:
            raise ValueError("unrelated failure classified as first use")


def preflight():
    check_first_use()
    # Validate generation and phase filtering without opening a GUI.
    for host in ("Safari", "TextEdit", "Keyboard", "FirstUse"):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            marker = "TsuguTrial0123456789ab"
            project = generate(work, marker, host)
            scheme = ET.parse(project / "xcshareddata/xcschemes/TextEditTests.xcscheme")
            description = (project / "project.pbxproj").read_text()
            refs = scheme.findall(".//BuildableReference")
            if not refs or any(ref.attrib["BlueprintIdentifier"] not in description for ref in refs):
                raise ValueError("missing target")
            source = (work / "TextEditTests.swift").read_text()
            if marker not in source or "SCRATCH_DOCUMENT_ID" in source or f"class {host}Tests:" not in source:
                raise ValueError("invalid UI test input")
    html = (HERE / "fixture.html").read_text()
    if "SCRATCH_DOCUMENT_ID" not in html or "default-src 'none'" not in html:
        raise ValueError("invalid local page")
    if diagnostic("TSUGU_UI standard-mismatch") != "standard-mismatch":
        raise ValueError("invalid diagnostic")
    print("Hosted UI project generation passed for TextEdit, Safari and Keyboard settings.")


def classify_crash(folder):
    """Report fixed stack categories only, never paths, exception text or AX data."""
    report = max(folder.glob("tsugu-ime*.ips"), key=lambda f: f.stat().st_mtime, default=None)
    if report is None:
        return
    try:
        raw = report.read_text(encoding="utf-8")
        data = json.loads(raw.split("\n", 1)[1])
        if data.get("procName") != "tsugu-ime":
            return
        signal = data.get("exception", {}).get("signal", "")
        if signal not in ("SIGSEGV", "SIGTRAP", "SIGABRT", "SIGBUS", "SIGILL"):
            signal = "other"
        stack = next((t["frames"] for t in data["threads"] if t.get("triggered")), [])
        symbols = ("panic", "abort", "objc_exception_throw", "objc_msgSend", "doesNotRecognizeSelector",
                   "raise", "insertText", "setMarkedText", "handleEvent", "updateCandidates",
                   "IMKCandidates", "IMKInputController", "IMKServer", "initWithServer", "activateServer",
                   "deactivateServer", "dispatch", "finish", "predict", "clear_panel", "borrow",
                   "client_object", "apply", "deliver", "decode_key", "commitComposition", "candidates",
                   "attributedSubstring", "selectedRange", "markedRange", "substringFromRange",
                   "NSApplication", "NSConnection", "NSXPCConnection", "retain", "release")
        print("Input method signal", signal)
        for name, frames in [("exception", data.get("lastExceptionBacktrace", [])), ("thread", stack)]:
            labels = []
            for f in frames[:48]:
                image = data["usedImages"][f["imageIndex"]]
                symbol = f.get("symbol", "")
                if image.get("name") == "InputMethodKit" and re.fullmatch(
                        r"[-+]\[[A-Za-z_0-9]+ [A-Za-z_0-9:]+\]", symbol):
                    labels.append(symbol)
                elif image.get("name") == "tsugu-ime":
                    offset = int(f["imageOffset"])
                    if not symbol and 0 <= offset < 2**30:
                        binary = Path.home() / "Library/Input Methods/Tsugu.app/Contents/MacOS/tsugu-ime"
                        result = subprocess.run(["atos", "-o", str(binary), "-l", "0x100000000",
                                                 hex(0x100000000 + offset)],
                                                capture_output=True, timeout=5)
                        symbol = result.stdout.decode(errors="replace")
                    labels.append("ime-" + next((s for s in symbols if s in symbol), "unknown"))
                else:
                    labels.extend(s for s in symbols if s in symbol)
            print(name, labels[:28])
    except (OSError, ValueError, IndexError, KeyError, TypeError, subprocess.TimeoutExpired):
        print("Cannot classify diagnostic")


@contextmanager
def prime_client(launch):
    """Keep only our synthetic client alive until the XCTest driver returns."""
    child = subprocess.Popen(launch, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL)
    try:
        # A single atomic write, below PIPE_BUF. Reject partial or extra
        # bytes and never print untrusted process output.
        if not select.select([child.stdout], [], [], 15)[0]:
            raise SystemExit("First-use client did not signal readiness.")
        signal = os.read(child.stdout.fileno(), 128)
        # Do not treat a failed conversion or commit as an activation issue.
        # Never pass child-supplied content through to the CI log.
        pending = ("background", "interrupted", "literal", "unmarked")
        failures = ("dirty", "reading", "candidate", "commit")
        stage = next((s for s in (*pending, *failures, "delivered")
                      if signal == f"TSUGU_PRIME {s}\n".encode("ascii")), None)
        if stage is None or child.poll() is not None:
            raise SystemExit("First-use client could not confirm its stage.")
        if stage in failures:
            raise SystemExit(f"First-use client failed at {stage}.")
        print(f"First-use client stage={stage}", flush=True)
        yield stage == "delivered", child
        if child.poll() is not None:
            raise SystemExit("First-use client stopped during the trial.")
    finally:
        child.stdin.close()
        child.stdout.close()
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=3)


def recheck_context(child):
    """Observe the still-running client. Never substitute it for a fresh process."""
    if child.poll() is not None:
        raise SystemExit("First-use client stopped during the trial.")
    child.stdin.write(b"\x01")
    child.stdin.flush()
    if not select.select([child.stdout], [], [], 15)[0]:
        raise SystemExit("Same-context check timed out.")
    signal = os.read(child.stdout.fileno(), 128)
    stages = ("literal", "background", "unmarked", "interrupted", "dirty", "replaced",
              "reading", "candidate", "commit", "delivered")
    stage = next((s for s in stages if signal == f"TSUGU_RECHECK {s}\n".encode("ascii")), None)
    if not stage:
        raise SystemExit("Invalid same-context response.")
    print(f"Original context after activation stage={stage}", flush=True)
    if stage in ("dirty", "reading", "candidate", "commit"):
        raise SystemExit("Original context failed conversion after activation.")


def text_document(root, title, *, create, repeat=False):
    # Use only the unique filename for identifying an older window. Never
    # read, edit or reopen the trigger document during the acceptance test.
    folder = root / ("tsugu-second-document" if repeat else "tsugu-first-document")
    if create:
        folder.mkdir(mode=0o700)
        document = folder / (title + ".txt")
        document.touch(exist_ok=False)
    if folder.is_symlink() or not folder.is_dir():
        raise SystemExit("Unexpected first-use document directory.")
    files = list(folder.glob("*.txt"))
    if (len(files) != 1 or not re.fullmatch(r"TsuguTrial[0-9a-f]{12}\.txt", files[0].name)
            or files[0].is_symlink() or not files[0].is_file()):
        raise SystemExit("Unexpected first-use document.")
    return files[0]


def trigger(work, title, *, repeat=False):
    """Elicit first use in a real document. This target cannot grant consent."""
    scratch = work / ("Repeat" if repeat else "Trigger")
    prior = title if repeat else ""
    if repeat:
        title = "TsuguTrial" + uuid.uuid4().hex[:12]
    project = generate(scratch, title, "TextEdit", prior)
    args = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
            "-destination", "platform=macOS", "-derivedDataPath", str(scratch / "Derived"),
            "-parallel-testing-enabled", "NO", "SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_TRIGGER_ONLY"]
    for action in ("build-for-testing", "test-without-building"):
        if action == "test-without-building":
            document = text_document(Path(os.environ["RUNNER_TEMP"]), title, create=True, repeat=repeat)
            if subprocess.run(["open", "-b", "com.apple.TextEdit", str(document)],
                              capture_output=True, timeout=15).returncode:
                raise SystemExit("Could not open the first-use fixture.")
        result = subprocess.run([*args, action], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=100)
        if result.returncode:
            log = result.stdout.decode(errors="replace")
            markers = set(re.findall(r"TSUGU_UI ([^\s]+)", log))
            if (action == "test-without-building" and result.returncode == 65
                    and markers in ({"host-interruption"}, {FIRST_USE}, {"textedit-key-background-settings"})):
                print("TextEdit interrupted. Inspect the Settings sheet independently.")
                return
            raise SystemExit("TextEdit trigger failed. " + diagnostic(log, compiling=action == "build-for-testing"))


def verify_result(result, timeout=30):
    summary = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary",
                              "--path", str(result)], capture_output=True, timeout=timeout)
    if summary.returncode:
        raise SystemExit("Unable to verify the XCTest result bundle.")
    try:
        counts = json.loads(summary.stdout)
    except (ValueError, UnicodeError):
        raise SystemExit("Invalid XCTest summary.") from None
    required = {"passedTests": 1, "failedTests": 0, "skippedTests": 0}
    # JSON true and 1.0 compare equal to 1 in Python. Only integer
    # counts are evidence, and optional totals must agree when present.
    optional = {"totalTestCount": 1, "expectedFailures": 0}
    if (not isinstance(counts, dict)
            or any(type(counts.get(k)) is not int or counts[k] != n for k, n in required.items())
            or any(k in counts and (type(counts[k]) is not int or counts[k] != n)
                   for k, n in optional.items())
            or counts.get("result", "Passed") != "Passed"):
        raise SystemExit("Expected exactly one passing XCTest with no failed or skipped tests.")


def run():
    if (sys.platform != "darwin" or os.getenv("GITHUB_ACTIONS") != "true"
            or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("RUNNER_OS") != "macOS" or not os.getenv("RUNNER_TEMP")):
        raise SystemExit("This trial requires a disposable GitHub-hosted macOS runner.")
    host = sys.argv[1] if len(sys.argv) > 1 else "TextEdit"
    probe = sys.argv[2:] == ["--probe"]
    if host == "FirstUse":
        if (sys.argv[2:] or os.getenv("GITHUB_REPOSITORY") != "mkusaka/tsugu"
                or os.getenv("GITHUB_REF") != "refs/heads/main"
                or os.getenv("GITHUB_EVENT_NAME") not in ("push", "workflow_dispatch")
                or os.getenv("TSUGU_CONFIRM_SOURCE") != "org.tsugu.inputmethod.Tsugu"):
            raise SystemExit("First-use trial requires the dedicated main workflow step.")
    elif host == "Keyboard":
        if sys.argv[2:]:
            raise SystemExit("Keyboard diagnostics do not accept flags.")
    elif host not in ("Safari", "TextEdit") or (sys.argv[2:] and not probe):
        raise SystemExit("Expected Keyboard, TextEdit or Safari. Only text hosts support --probe.")
    # The hosted image can preload TextEdit without opening a document.
    # XCTest still requires exactly one window matching the random fixture
    # before sending any key. Never close an existing window to make it pass.
    work = Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"], prefix="tsugu-ui-"))
    title = "TsuguTrial" + uuid.uuid4().hex[:12]
    root = Path(os.environ["RUNNER_TEMP"])
    reuse = host == "TextEdit" and not probe and (root / "tsugu-first-document").exists()
    prior = text_document(root, title, create=False).stem if reuse else ""
    second = ""
    if reuse and (root / "tsugu-second-document").exists():
        second = text_document(root, title, create=False, repeat=True).stem
    project = generate(work, title, host, prior, second)
    if host == "FirstUse":
        launch = [str(Path(os.environ["RUNNER_TEMP"]) / "InputHost.app/Contents/MacOS/InputHost"), "--prime", title]
    elif host == "Keyboard":
        launch = ["open", "-b", "com.apple.systempreferences",
                  "x-apple.systempreferences:com.apple.Keyboard-Settings.extension?InputSources"]
    elif host == "Safari":
        document = work / (title + ".html")
        html = (HERE / "fixture.html").read_text(encoding="utf-8")
        document.write_text(html.replace("SCRATCH_DOCUMENT_ID", title), encoding="utf-8")
    else:
        document = work / (title + ".txt")
        document.touch(exist_ok=False)
    if host in ("TextEdit", "Safari"):
        launch = ["open", "-b", f"com.apple.{host}", str(document)]
    result = work / "Trial.xcresult"
    command = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
               "-destination", "platform=macOS", "-derivedDataPath", str(work / "Derived"),
               "-parallel-testing-enabled", "NO"]
    if host == "FirstUse":
        command.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_FIRST_USE")
    elif probe:
        command.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE")
    elif host == "Keyboard":
        command.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_KEYBOARD")
    for action in ("build-for-testing", "test-without-building"):
        args = command.copy()
        priming = host == "FirstUse" and action == "test-without-building"
        if action == "test-without-building":
            if not priming:
                opened = subprocess.run(launch, capture_output=True, timeout=15)
                if opened.returncode:
                    raise SystemExit(f"{host} could not open the test target.")
            args.extend(["-resultBundlePath", str(result)])
        log = work / (action + ".log")
        client = prime_client(launch) if priming else nullcontext((False, None))
        with client as (delivered, child):
            if not delivered:
                if priming:
                    trigger(work, title)
                print(f"{host} XCTest {action}", flush=True)
                with log.open("wb") as output:
                    status = subprocess.run([*args, action], stdout=output, stderr=subprocess.STDOUT,
                                            timeout=(100 if priming else 300) if action == "test-without-building" else 120)
                if priming and not status.returncode:
                    if child.poll() is not None:
                        raise SystemExit("First-use client stopped during the trial.")
                    verify_result(result)
                    recheck_context(child)
        if delivered:
            print("Synthetic IMK reading, candidate and commit verified. No Settings interaction.")
            return
        if status.returncode:
            crashed = False
            if action == "test-without-building" and host != "Keyboard" and not probe:
                reports = Path.home() / "Library/Logs/DiagnosticReports"
                crashed = any(reports.glob("tsugu-ime*.ips"))
                classify_crash(reports)
                active = subprocess.run(["pgrep", "-x", "tsugu-ime"],
                                        capture_output=True, timeout=5).returncode == 0
                print(f"Input method running={active}, crash report present={crashed}", flush=True)
            output = log.read_text(errors="replace")
            reason = (diagnostic(output, compiling=True) if action == "build-for-testing" else
                      runtime_failure(output, host, probe=probe, crashed=crashed))
            raise SystemExit(f"{action} exited {status.returncode}. {reason}")
    if host != "FirstUse":
        verify_result(result)
    if host == "FirstUse":
        print("Tsugu first-use sheet closed. Verify input independently.", flush=True)
        # Prove delivery before the parent restores the original source.
        # If a new client still sees pending activation, permit one more
        # independently verified sheet. Never retry a failed XCTest.
        with prime_client(launch) as (delivered, child):
            if delivered:
                print("Verified IMK delivery before restoring the keyboard.")
                return
            print("New client still pending. Inspect for a second activation sheet.", flush=True)
            trigger(work, title, repeat=True)
            second = work / "Second.xcresult"
            with (work / "second.log").open("wb") as output:
                repeat = subprocess.run([*command, "-resultBundlePath", str(second),
                                         "test-without-building"], stdout=output,
                                        stderr=subprocess.STDOUT, timeout=90)
            if repeat.returncode:
                reason = diagnostic((work / "second.log").read_text(errors="replace"))
                raise SystemExit("Second activation check failed. " + reason)
            verify_result(second)
            recheck_context(child)
        with prime_client(launch) as (delivered, child):
            if not delivered:
                raise SystemExit("Input still pending after two verified activation sheets.")
            print("Verified IMK delivery after a second activation sheet.")
    elif host == "Keyboard":
        print("Settings trial returned. Verify source state separately through TIS.")
    elif probe:
        print(f"{host} physical key and accessibility probe passed. IME untested.")
    else:
        print(f"{host} XCTest passed. Standard conversion and SKK verified.")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--preflight"]:
            preflight()
        else:
            run()
    except subprocess.TimeoutExpired:
        raise SystemExit("Desktop XCTest timed out. Check runner UI availability and permissions.")
    except (OSError, ValueError) as error:
        raise SystemExit(f"Desktop XCTest setup or result error ({type(error).__name__}).")
