"""Hosted VS Code and Cursor input source trial, independent of the inline provider.

Run bash tests/desktop/vscode.sh [--cursor] --ime on the disposable desktop.
Append --probe for a digit-only host check without selecting Tsugu.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import time
import uuid

import editor
UI = Path(__file__).resolve().parents[1] / "macos-ui"
sys.path.insert(0, str(UI))
import runner

APP = Path("/Applications/Visual Studio Code.app/Contents")
VSCODE = "com.microsoft.VSCode"
CURSOR = "com.todesktop.230313mzl4w4u92"
TEST = Path(__file__).with_suffix(".cjs")
STEPS = ["ready", "converted", "saved"]
FAILURES = {"workspace", "isolation", "startup-terminal", "focus", "initial", "selection", "save", "disk",
            "timeout", "mismatch", "literal", "terminal-open", "terminal-save", "terminal-before-edit", "terminal-after-edit", "switched", "clean",
            "selection-count", "selection-range", "selection-offset", "selection-drift"}


def require(ok, reason):
    if not ok:
        raise SystemExit("Editor IME trial failed. " + reason)


def prepare(work, marker, probe, bundle):
    require(bundle in (VSCODE, CURSOR), "Unknown editor.")
    project = runner.generate(work, marker, "EditorIME")
    # Use the existing XCTest project but never append physical key helpers.
    swift = (UI / "EditorIMETests.swift").read_text().replace("SCRATCH_DOCUMENT_ID", marker)
    swift = swift.replace("SCRATCH_EDITOR_BUNDLE", bundle)
    swift = swift.replace("SCRATCH_ARMED_URL", (work.resolve() / (marker + ".armed")).as_uri())
    (work / "TextEditTests.swift").write_text(swift)
    profile = work / "profile"
    settings = profile / "User/settings.json"
    settings.parent.mkdir(parents=True)
    cfg = {
        "telemetry.telemetryLevel": "off", "update.mode": "none",
        "extensions.autoUpdate": False, "extensions.autoCheckUpdates": False,
        "chat.disableAIFeatures": True, "workbench.startupEditor": "none",
        "window.title": "${activeEditorShort}", "editor.accessibilitySupport": "on",
        "editor.inlineSuggest.enabled": False, "editor.quickSuggestions": False,
        "editor.wordBasedSuggestions": "off", "files.autoSave": "off",
        "terminal.integrated.enablePersistentSessions": False,
        "terminal.integrated.hideOnStartup": "always",
        "terminal.integrated.shellIntegration.enabled": False,
        "files.insertFinalNewline": False, "files.encoding": "utf8",
    }
    if bundle == CURSOR:
        # No shell is needed for this isolated document test. If the host
        # opens one automatically, let it exit without accepting input.
        inert = {"path": "/usr/bin/true", "args": []}
        cfg.update({"terminal.integrated.profiles.osx": {"TsuguFixture": inert},
                    "terminal.integrated.defaultProfile.osx": "TsuguFixture",
                    "terminal.integrated.automationProfile.osx": inert})
    settings.write_text(json.dumps(cfg))
    extension = work / "fixture"
    extension.mkdir()
    (extension / "package.json").write_text(json.dumps({
        "name": "ime-observer", "publisher": "tsugu-tests", "version": "0.0.1",
        "engines": {"vscode": "^1.90.0"}, "main": "./extension.cjs",
        "activationEvents": ["onStartupFinished"],
    }))
    (extension / "extension.cjs").write_text("exports.activate = () => {}\n")
    options = ["--new-window", "--disable-extensions", "--disable-updates", "--disable-telemetry",
               "--skip-welcome", "--skip-release-notes", "--force-renderer-accessibility",
               f"--user-data-dir={profile}", f"--extensions-dir={work / 'extensions'}",
               f"--extensionDevelopmentPath={extension}", f"--extensionTestsPath={TEST}"]
    build = ["xcodebuild", "-project", str(project), "-scheme", "TextEditTests",
             "-destination", "platform=macOS", "-derivedDataPath", str(work / "Derived"),
             "-parallel-testing-enabled", "NO"]
    if probe:
        build.append("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE")
    return build, options


def progress(work):
    report = work / "progress"
    if not report.is_file():
        return []
    require(report.stat().st_size <= 512, "Invalid report.")
    lines = report.read_text().splitlines()
    for line in lines:
        if line.startswith("failed-"):
            reason = line.removeprefix("failed-")
            require(False, reason if reason in FAILURES else "Unexpected extension failure.")
    require(lines == STEPS[:len(lines)], "Unexpected extension stage.")
    return lines


def run_xcode(command, action, timeout):
    print("Editor IME", action, flush=True)
    result = subprocess.run([*command, action], stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
    if result.returncode:
        log = result.stdout.decode(errors="replace")
        for stage in ("matched-process", "attached", "matched-window", "activation-accepted",
                      "activation-refused", "matched-target", "typed"):
            if "TSUGU_EDITOR_STAGE " + stage in log:
                print("Editor target reached", stage, flush=True)
        raise SystemExit("Editor IME " + action + " failed. " + runner.diagnostic(log))


def verify(work, marker, probe, status):
    require(progress(work) == STEPS and status == 0, "Missing extension verification.")
    expected = "7" if probe else "日本語"
    require((work / (marker + ".txt")).read_bytes() == expected.encode(), "Unexpected saved bytes.")


def verified_editor(work, cursor, staged):
    if cursor:
        require(subprocess.run(["ditto", cursor, staged], capture_output=True,
                               timeout=60).returncode == 0, "Cursor staging.")
    app, bundle = (staged / "Contents", CURSOR) if cursor else (APP, VSCODE)
    info = plistlib.loads((app / "Info.plist").read_bytes())
    require(info.get("CFBundleIdentifier") == bundle, "Unexpected application.")
    executable = app / "MacOS" / info["CFBundleExecutable"]
    require(executable.parent == app / "MacOS" and executable.is_file(), "Missing binary.")
    require(subprocess.run(["codesign", "--verify", "--deep", "--strict", app.parent],
                           timeout=45, capture_output=True).returncode == 0, "App signature.")
    if cursor:
        # Register the already verified, staged copy in this disposable
        # login before requesting an XCTest proxy for its identifier.
        code = """
import CoreServices
import Foundation
let url = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
guard Bundle(url: url)?.bundleIdentifier == "com.todesktop.230313mzl4w4u92" else { exit(1) }
exit(LSRegisterURL(url as CFURL, true) == 0 ? 0 : 1)
"""
        source = work / "Register.swift"
        source.write_text(code)
        require(subprocess.run(["xcrun", "swift", source, staged], capture_output=True,
                               timeout=90).returncode == 0, "Cursor registration.")
    return executable


def trial(work, probe, cursor, staged=None):
    bundle = CURSOR if cursor else VSCODE
    name = "Cursor" if cursor else "VS Code"
    print("Testing isolated editor:", name, flush=True)
    marker = "TsuguTrial" + uuid.uuid4().hex[:12]
    command, options = prepare(work, marker, probe, bundle)
    # Build only the standalone XCTest target while preparing the app.
    # Neither the editor nor the UI test may start until both checks pass.
    with ThreadPoolExecutor(max_workers=1) as worker:
        build = worker.submit(run_xcode, command, "build-for-testing", 120)
        executable = verified_editor(work, cursor, staged)
        build.result()
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("TSUGU_", "VSCODE_", "ELECTRON_", "NODE_OPTIONS"))}
    env.update(TSUGU_IME_FIXTURE=str(work), TSUGU_IME_MARKER=marker,
               TSUGU_IME_TRIAL="digit" if probe else "conversion", TSUGU_IME_CURSOR="1" if cursor else "0")
    quiet = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with subprocess.Popen([str(executable), *options], env=env, **quiet) as host:
        try:
            deadline = time.monotonic() + 75
            next_focus = 0
            while progress(work) != ["ready"]:
                require(host.poll() is None and time.monotonic() < deadline, "Editor did not become ready.")
                if (work / "needs-focus").is_file() and time.monotonic() >= next_focus:
                    subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", editor.FOCUS,
                                    str(host.pid), bundle], timeout=4, **quiet)
                    next_focus = time.monotonic() + 1
                time.sleep(.15)
            if (work / "startup-terminal-seen").exists():
                print("Editor startup terminal observed and closed before arming XCTest.", flush=True)
            result = work / "Trial.xcresult"
            try:
                run_xcode(command + ["-resultBundlePath", str(result)], "test-without-building", 90)
            except SystemExit:
                # The observer can independently abort the key sequence.
                progress(work)
                raise
            (work / "keys-finished").touch(exist_ok=False)
            verify(work, marker, probe, host.wait(timeout=25))
        finally:
            editor.stop(host)
    summary = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary",
                              "--path", str(result)], capture_output=True, timeout=20)
    require(summary.returncode == 0, "Missing result.")
    counts = json.loads(summary.stdout)
    require(isinstance(counts, dict) and all(type(counts.get(k)) is int and counts[k] == n
            for k, n in [("passedTests", 1), ("failedTests", 0), ("skippedTests", 0)]),
            "Expected one passing XCTest.")
    print(f"{name} digit probe passed. IME untested." if probe else
          f"{name} IME conversion verified by XCTest, document changes and saved UTF-8 bytes.")


def preflight(work, bundle):
    marker = "TsuguTrial0123456789ab"
    command, options = prepare(work, marker, False, bundle)
    swift = (work / "TextEditTests.swift").read_text()
    require(f'let bundle = "{bundle}"' in swift and marker in swift and "window.textViews" in swift and "CGEvent" not in swift
            and "area.typeKey" in swift and "app.typeKey" not in swift
            and "SCRATCH_DOCUMENT_ID" not in swift, "Unexpected key target.")
    require("RunLoop.main.run(until:" in swift and swift.count("target.processIdentifier == original.processIdentifier") == 2
            and "app.activate()" not in swift and "app.launch()" not in swift, "Unexpected focus guard.")
    require((work.resolve() / (marker + ".armed")).as_uri() in swift and
            "SCRATCH_ARMED_URL" not in swift and "armed.path" in swift, "Missing observer guard.")
    require("--disable-extensions" in options and "--extensionTestsPath=" + str(TEST) in options
            and "TSUGU_HOST_PROBE" not in str(command), "Unexpected profile.")
    require(subprocess.run(["node", "--check", TEST], capture_output=True, timeout=5).returncode == 0,
            "Extension syntax.")
    with tempfile.TemporaryDirectory(dir=work) as control:
        probe, _ = prepare(Path(control), marker, True, bundle)
        require("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE" in probe, "Missing control.")
    (work / "progress").write_text("\n".join(STEPS))
    file = work / (marker + ".txt")
    file.write_text("日本語")
    verify(work, marker, False, 0)
    for text in ("nihongo", "日本語\n", "にほんご", "7"):
        file.write_text(text)
        try:
            verify(work, marker, False, 0)
        except SystemExit:
            continue
        raise SystemExit("Accepted invalid IME evidence.")
    verify(work, marker, True, 0)
    print("Editor IME fixture and result checks passed.")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--preflight"]:
            for bundle in (VSCODE, CURSOR):
                with tempfile.TemporaryDirectory() as tmp:
                    preflight(Path(tmp), bundle)
        else:
            args = sys.argv[1:]
            cursor = None
            if len(args) >= 2 and args[0] == "--cursor":
                cursor = Path(args[1])
                require(cursor.is_absolute() and cursor.name == "Cursor.app"
                        and not cursor.is_symlink(), "Expected pinned Cursor.")
                args = args[2:]
            require(args in ([], ["--probe"]) and sys.platform == "darwin"
                    and os.getuid() != 0 and os.getenv("RUNNER_TEMP") and all(
                        os.getenv(k) == v for k, v in dict(CI="true", GITHUB_ACTIONS="true",
                        RUNNER_ENVIRONMENT="github-hosted", RUNNER_OS="macOS").items()),
                    "Requires an isolated hosted macOS runner.")
            with tempfile.TemporaryDirectory(prefix="tsugu-ime-", dir="/var/tmp") as tmp:
                if cursor is None:
                    trial(Path(tmp).resolve(), args == ["--probe"], None)
                else:
                    # Launch Services may decline to register applications
                    # under the temporary directory. Keep the verified copy
                    # in a unique disposable Applications subdirectory.
                    applications = Path.home() / "Applications"
                    applications.mkdir(exist_ok=True)
                    require(not applications.is_symlink(), "Unexpected applications directory.")
                    with tempfile.TemporaryDirectory(dir=applications, prefix="Tsugu-") as folder:
                        staged = Path(folder) / "Cursor.app"
                        trial(Path(tmp).resolve(), args == ["--probe"], cursor, staged)
    except (OSError, KeyError, ValueError, plistlib.InvalidFileException, subprocess.SubprocessError):
        sys.exit("Editor IME setup, execution or result verification failed.")
