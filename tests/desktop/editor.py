"""Launch a real editor and daemon using only temporary synthetic documents."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]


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
           if not key.startswith(("TSUGU_", "VSCODE_"))}
    env["TSUGU_HOME"] = str(home)
    quiet = dict(env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with subprocess.Popen([ROOT / "target/release/tsugud"], **quiet) as daemon:
        try:
            for _ in range(100):
                if (home / "tsugu.sock").is_socket():
                    break
                time.sleep(.05)
            else:
                raise SystemExit("Disposable daemon did not start")
            status = None
            try:
                status = subprocess.run([
                    editor, "--new-window", "--disable-extensions", "--disable-updates",
                    "--disable-telemetry", "--skip-welcome", "--skip-release-notes",
                    "--user-data-dir=" + str(profile), "--extensions-dir=" + str(work / "extensions"),
                    "--extensionDevelopmentPath=" + str(ROOT / "frontends/vscode"),
                    "--extensionTestsPath=" + str(ROOT / "tests/desktop/extension.cjs"),
                ], timeout=100, **quiet).returncode
            except subprocess.TimeoutExpired:
                print("Extension host timed out")
            stages = home / "stages"
            observed = stages.read_text().splitlines() if stages.exists() else []
            required = ["activated", "committed", "excluded", "reactivated"]
            for step in required:
                print("Extension host", step, "passed" if step in observed else "unverified")
            if status != 0 or observed != required:
                raise SystemExit("Editor integration did not complete")
        finally:
            daemon.terminate()


if __name__ == "__main__":
    if sys.platform != "darwin" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("Requires an isolated hosted macOS runner")
    # A short private directory fits the Darwin Unix socket limit.
    with tempfile.TemporaryDirectory(prefix="tsugu-", dir="/var/tmp") as tmp:
        run(Path(tmp), sys.argv[1])
