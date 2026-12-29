"""Opt-in macOS smoke tests. Never run on existing documents or unattended."""
import argparse
import json
import plistlib
import re
import secrets
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# The target is checked again before each event. Never send clipboard, save,
# close, quit or destructive editing shortcuts to any application.
EVENT = """
on run argv
    set wantedID to item 1 of argv
    set marker to item 2 of argv
    set keyNumber to item 3 of argv as integer
    tell application "System Events"
        set host to first application process whose frontmost is true
        if bundle identifier of host is not wantedID then return "inactive"
        if (count of windows of host) is 0 then return "no window"
        if name of front window of host does not contain marker then return "wrong window"
        if wantedID is not "com.apple.Safari" then
            set focus to value of attribute "AXFocusedUIElement" of host
            if (role of focus) is not "AXTextArea" then return "wrong editor"
        end if
        if keyNumber is 38 then
            key code 38 using {control down, shift down}
        else if keyNumber is not -1 then
            key code keyNumber
        end if
        return "ok"
    end tell
end run
"""

OPEN_SAFARI = """
on run argv
    tell application "Safari"
        activate
        make new document with properties {URL:(item 1 of argv)}
    end tell
end run
"""

IDS = {
    "safari": "com.apple.Safari",
    "code": "com.microsoft.VSCode",
    "cursor": "com.todesktop.230313mzl4w4u92",
}


def applescript(script, *args):
    result = subprocess.run(
        ["osascript", "-", *map(str, args)], input=script, text=True,
        capture_output=True, timeout=10, check=False,
    )
    if result.returncode:
        raise RuntimeError("Automation failed. Check Accessibility and Automation permissions.")
    return result.stdout.strip()


def wait_for(predicate, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if predicate():
            return
        time.sleep(0.2)
    raise RuntimeError("Expected test document or conversion not observed. Stopping.")


def open_fixture(target, root, marker):
    if target == "safari":
        fixture = root / "input.html"
        fixture.write_text(
            '<!doctype html><meta charset=utf-8>'
            '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; '
            'script-src \'unsafe-inline\'"><textarea autofocus></textarea><script>'
            'const t = document.querySelector("textarea");'
            'let composing = false;'
            't.addEventListener("compositionstart", () => {composing = true; refresh();});'
            't.addEventListener("compositionend", () => {composing = false; refresh();});'
            'function refresh() {document.title = document.activeElement !== t ? "paused" : '
            f'!composing && t.value === "日本語" ? "{marker}-passed" : "{marker}";}}'
            'for (const key of ["focus", "blur", "input"]) '
            't.addEventListener(key,refresh); t.focus(); refresh();</script>',
            encoding="utf-8",
        )
        applescript(OPEN_SAFARI, fixture.as_uri())
        return lambda: applescript(EVENT, IDS[target], marker + "-passed", -1) == "ok"

    fixture = root / (marker + ".txt")
    fixture.touch()
    profile = root / "profile"
    user = profile / "User"
    user.mkdir(parents=True)
    (user / "settings.json").write_text(json.dumps({
        "files.autoSave": "afterDelay", "files.autoSaveDelay": 250,
        "telemetry.telemetryLevel": "off", "update.mode": "none",
        "editor.accessibilitySupport": "on", "window.title": "${activeEditorShort}",
        "editor.inlineSuggest.enabled": False, "workbench.startupEditor": "none",
        "extensions.autoCheckUpdates": False, "extensions.autoUpdate": False,
    }), encoding="utf-8")
    subprocess.run([
        "open", "-n", "-b", IDS[target], "--args", "--new-window",
        "--user-data-dir", str(profile), "--extensions-dir", str(root / "extensions"),
        "--disable-extensions", "--skip-welcome", str(fixture),
    ], check=True, capture_output=True)
    return lambda: fixture.read_text(encoding="utf-8").rstrip("\r\n") == "日本語"


def exercise_conversion(target, marker, verify):
    wait_for(lambda: applescript(EVENT, IDS[target], marker, -1) == "ok", 25)
    # Standard mode, Kana, nihongo, Space, Return on a US keyboard.
    for key in (38, 104, 45, 34, 4, 31, 45, 5, 31, 49, 36):
        if applescript(EVENT, IDS[target], marker, key) != "ok":
            raise RuntimeError("Unexpected focus change. Stopping.")
        time.sleep(0.1)
    wait_for(verify, 5)


def run(target):
    marker = "Tsugu-" + secrets.token_hex(8)
    with tempfile.TemporaryDirectory(prefix="tsugu-gui-") as scratch:
        verify = open_fixture(target, Path(scratch), marker)
        try:
            exercise_conversion(target, marker, verify)
            print("Standard conversion passed.")
        finally:
            input("Close the scratch window or isolated editor instance, then press Return. ")


def preflight_faults():
    """Drive the real conversion loop against simulated System Events replies."""
    from unittest.mock import Mock, patch

    marker = "Tsugu-simulation"
    sequence = [-1, 38, 104, 45, 34, 4, 31, 45, 5, 31, 49, 36]

    def simulate(target, fault_at=None, failure="inactive", converted=True):
        seen = []
        verify = Mock(return_value=converted)

        def reply(argv, **kwargs):
            assert argv[:-1] == ["osascript", "-", IDS[target], marker]
            assert kwargs["input"] == EVENT
            seen.append(int(argv[-1]))
            if len(seen) - 1 != fault_at:
                return subprocess.CompletedProcess(argv, 0, "ok")
            if failure == "timeout":
                raise subprocess.TimeoutExpired(argv, 10)
            if failure == "denied":
                return subprocess.CompletedProcess(argv, 1, "", "private client text")
            return subprocess.CompletedProcess(argv, 0, failure)

        # Skip both polling deadlines deterministically without opening any app.
        with patch.object(subprocess, "run", side_effect=reply), \
                patch.object(time, "sleep"), \
                patch.object(time, "monotonic", side_effect=[0, 0, 30, 30, 60]):
            try:
                exercise_conversion(target, marker, verify)
            except (RuntimeError, subprocess.TimeoutExpired) as error:
                assert fault_at is not None or not converted
                assert "private client text" not in str(error)
                if failure == "timeout":
                    assert isinstance(error, subprocess.TimeoutExpired)
            else:
                assert fault_at is None and converted
        assert seen == (sequence if fault_at is None else sequence[:fault_at + 1])
        assert verify.call_count == int(fault_at is None)

    for target in IDS:
        simulate(target)
        simulate(target, converted=False)
        simulate(target, 0)
        for index in range(1, len(sequence)):
            simulate(target, index, "wrong window")
        for reason in ["inactive", "wrong editor", "no window", "denied", "timeout", ""]:
            simulate(target, 5, reason)


def preflight():
    """Exercise every fixture and both focus branches without injecting events."""
    from unittest.mock import patch

    preflight_faults()
    # Pin the live scratch-document sequences and their exact checkpoints.
    # The portable Rust test also replays these same key codes through Session.
    script = Path(__file__).with_name("textedit.applescript").read_text(encoding="utf-8")
    sequences = re.findall(r"repeat with k in \{([0-9, ]+)\}", script)
    edited = [45, 34, 5, 31, 123, 4, 31, 45, 124]
    assert [list(map(int, codes.split(","))) for codes in sequences] == [
        [104, 45, 34, 4, 31, 45, 5, 31, 49, 36], edited + [49, 53, 53], edited + [36],
    ]
    assert script.count('my pressKey(contents of k, "plain", expectedWindow)') == 3
    assert re.findall(r'if \(text of scratch as string\) is not "([^"]+)"', script) == [
        "日本語", "日本語", "日本語にほんご", "日本語にほんご書く",
    ]
    source = Path(__file__).resolve().parents[1]
    with (source / "resources/Info.plist").open("rb") as stream:
        info = plistlib.load(stream)
    native = (source / "src/native.rs").read_text(encoding="utf-8")
    assert info["LSBackgroundOnly"] is True
    assert info["CFBundleExecutable"] == "tsugu-ime"
    assert info["TISIntendedLanguage"] == "ja"
    assert info["TISInputSourceID"] == info["CFBundleIdentifier"]
    assert info["InputMethodConnectionName"] == info["CFBundleIdentifier"] + "_Connection"
    assert info["InputMethodConnectionName"] in native
    assert info["InputMethodServerControllerClass"] in native
    assert info["tsInputMethodIconFileKey"] == "Tsugu.png"
    assert {"Hira", "Kana", "Hani", "Latn"} <= set(info["tsInputMethodCharacterRepertoireKey"])

    for target in IDS:
        with tempfile.TemporaryDirectory(prefix="tsugu-preflight-") as tmp:
            root = Path(tmp)
            with patch.object(subprocess, "run") as call:
                call.return_value.returncode = 0
                call.return_value.stdout = "ok"
                verify = open_fixture(target, root, "Tsugu-check")
                if target == "safari":
                    content = (root / "input.html").read_text(encoding="utf-8")
                    assert "Tsugu-check-passed" in content and "default-src 'none'" in content
                    assert "!composing &&" in content and "compositionend" in content
                    assert verify()
                else:
                    assert not verify()
                    (root / "Tsugu-check.txt").write_text("日本語", encoding="utf-8")
                    assert verify()
                    assert "--disable-extensions" in call.call_args.args[0]
                call.return_value.stdout = "wrong window"
                assert applescript(EVENT, IDS[target], "Tsugu-check", -1) != "ok"
    if sys.platform == "darwin":
        with tempfile.TemporaryDirectory(prefix="tsugu-compile-") as tmp:
            scripts = [EVENT, OPEN_SAFARI, script]
            for i, source in enumerate(scripts):
                subprocess.run(
                    ["osacompile", "-o", str(Path(tmp) / f"check-{i}.scpt"), "-e", source],
                    check=True, capture_output=True,
                )
    print("GUI fixtures passed preflight. No apps opened or key events sent.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("target", choices=IDS, nargs="?")
    parser.add_argument("--preflight", action="store_true")
    parser.add_argument("--dedicated-login", action="store_true")
    args = parser.parse_args()
    if args.preflight:
        preflight()
        sys.exit(0)
    if not args.target or not args.dedicated_login:
        parser.error("Specify a target and --dedicated-login.")
    if sys.platform != "darwin" or not sys.stdin.isatty():
        parser.error("Use an interactive macOS test login.")
    try:
        run(args.target)
    except (RuntimeError, OSError, subprocess.SubprocessError):
        sys.exit("Smoke test incomplete. Check the dedicated test login, input source and permissions.")
