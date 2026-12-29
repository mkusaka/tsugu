"""After cargo xtask bundle, run python3 tests/signed_bundle.py on macOS.

Only the read-only doctor subcommand runs, with an isolated synthetic home.
No input source is registered and no packaged executable or agent is started.
Use --preflight for portable validation without Apple tools or a built bundle.
"""
import argparse
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "org.tsugu.inputmethod.Tsugu"
OTHER_ID = "org.tsugu.fixture.Other"
SOURCE = ROOT / "target/bundle/Tsugu.app"
SIGN = "/usr/bin/codesign"


def metadata_matches(info):
    required = {
        "CFBundleIdentifier": APP_ID,
        "CFBundleExecutable": "tsugu-ime",
        "CFBundlePackageType": "APPL",
        "InputMethodConnectionName": APP_ID + "_Connection",
        "InputMethodServerControllerClass": "TsuguInputController",
        "TISInputSourceID": APP_ID,
        "TISIntendedLanguage": "ja",
        "tsInputMethodIconFileKey": "Tsugu.png",
    }
    return (isinstance(info, dict) and info.get("LSBackgroundOnly") is True
            and all(info.get(key) == value for key, value in required.items()))


def identity_matches(details):
    # codesign writes its display output to stderr. Never log this output,
    # which can include a local path and information about a signing identity.
    ids = [line for line in details.splitlines() if line.startswith(b"Identifier=")]
    return ids == [b"Identifier=" + APP_ID.encode("ascii")]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def preflight():
    plist = ROOT / "frontends/macos/resources/Info.plist"
    info = plistlib.loads(plist.read_bytes())
    require(metadata_matches(info), "Source plist does not describe Tsugu")
    # A retained TISInputSourceID must not mask a different bundle identifier.
    for key in ("CFBundleIdentifier", "CFBundleExecutable", "InputMethodConnectionName",
                "TISInputSourceID", "InputMethodServerControllerClass", "LSBackgroundOnly"):
        require(not metadata_matches({**info, key: OTHER_ID}), "Wrong metadata accepted")
    valid = f"Identifier={APP_ID}\n".encode("ascii")
    require(identity_matches(b"Format=app bundle\n" + valid), "Expected identity rejected")
    for details in (b"", valid * 2, valid.rstrip() + b".Other", b"Team" + valid):
        require(not identity_matches(details), "Unexpected signature identity accepted")
    print("Bundle metadata and signing identity parser preflight passed.")


def staged_test(home):
    # Isolate doctor even if this login already has a real Tsugu installation.
    env = {"HOME": str(home), "CFFIXED_USER_HOME": str(home), "TMPDIR": str(home),
           "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"}

    def run(*args):
        return subprocess.run(args, cwd=home, env=env, capture_output=True,
                              timeout=60, check=False)

    def signed(path):
        return run(SIGN, "--verify", "--strict", "--deep", path).returncode == 0

    def identified(path):
        result = run(SIGN, "--display", "--verbose=4", path)
        return result.returncode == 0 and identity_matches(result.stderr)

    def doctor():
        return run(ROOT / "target/debug/xtask", "doctor").returncode == 0

    require(SOURCE.is_dir() and not SOURCE.is_symlink(), "Run cargo xtask bundle first")
    require(not any(p.is_symlink() for p in SOURCE.rglob("*")), "Unexpected symlink")
    directory = home / "Library/Input Methods"
    directory.mkdir(parents=True)
    stage = directory / ".Tsugu.staging.app"
    app = directory / "Tsugu.app"
    require(run("/usr/bin/ditto", SOURCE, stage).returncode == 0, "Staging failed")
    require(signed(stage) and identified(stage), "Wrong staged signature or identifier")
    stage.rename(app)
    contents = app / "Contents"
    plist = contents / "Info.plist"
    info = plistlib.loads(plist.read_bytes())
    require(metadata_matches(info), "Staged IMK metadata mismatch")
    daemon = contents / "MacOS/tsugud"
    for executable in (daemon, contents / "MacOS/tsugu-ime"):
        require(executable.is_file() and os.access(executable, os.X_OK),
                "Expected an executable IME and daemon")
    require(signed(daemon), "Nested daemon signature failed")
    require(doctor(), "Doctor rejected a valid relocated bundle")

    # Change only disposable copies. Reverify after restoration so a failed
    # command or unavailable tool cannot masquerade as corruption detection.
    icon = contents / "Resources/Tsugu.png"
    require(icon.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), "Missing input source icon")
    for target in (icon, daemon):
        saved = home / "saved"
        target.rename(saved)
        target.write_bytes(b"damaged fixture")
        if target == daemon:
            target.chmod(0o755)
            require(not signed(target), "Invalid nested signature accepted")
        require(not signed(app) and not doctor(), "Tampered bundle accepted")
        saved.replace(target)
        require(signed(app) and doctor(), "Restoring the sealed file failed")

    # A valid ad hoc signature alone does not establish the app identity.
    # The source bundle, installed applications and signing keys are untouched.
    info["CFBundleIdentifier"] = OTHER_ID
    plist.write_bytes(plistlib.dumps(info))
    require(run(SIGN, "--force", "--sign", "-", "--identifier", OTHER_ID, app).returncode == 0,
            "Could not sign the unrelated test fixture")
    require(signed(app), "Unrelated signature control failed")
    require(not identified(app) and not doctor(), "Unrelated signed app accepted")
    require(not (home / "Library/LaunchAgents").exists(), "Unexpected launch agent")
    print("Staging, relocation, doctor, signature integrity and identity checks passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--preflight", action="store_true")
    args = parser.parse_args()
    try:
        preflight()
        if not args.preflight:
            if sys.platform != "darwin":
                sys.exit("Staged signature verification requires macOS.")
            with tempfile.TemporaryDirectory(prefix="tsugu-stage-") as tmp:
                staged_test(Path(tmp))
    except ValueError as error:
        sys.exit(str(error))
    except (OSError, subprocess.SubprocessError, plistlib.InvalidFileException):
        sys.exit("Staged check incomplete. Verify the local bundle and toolchain.")
