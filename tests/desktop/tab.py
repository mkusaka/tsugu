"""Exercise the AppKit Tab probe against a disposable, local tsugud."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
SCOPE = "org.tsugu.tab-probe"


def request(home, **arguments):
    message = dict(scope=SCOPE, language="text", **arguments)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.connect(str(home / "tsugu.sock"))
        client.sendall(json.dumps(message).encode() + b"\n")
        with client.makefile("rb") as reply:
            return json.loads(reply.readline(65536))


@contextmanager
def fixture():
    # A short private path keeps the Unix socket below Darwin's name limit.
    with tempfile.TemporaryDirectory(prefix="tsugu-tab-", dir="/tmp") as tmp:
        home = Path(tmp)
        (home / "completion.allow").write_text(SCOPE + "\n", encoding="utf-8")
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env.update(TSUGU_HOME=tmp, TSUGU_COMPLETION_MS="3000")
        with subprocess.Popen([BIN / "tsugud"], env=env) as daemon:
            try:
                for _ in range(100):
                    if daemon.poll() is not None:
                        raise RuntimeError("Disposable daemon exited during startup")
                    if (home / "tsugu.sock").is_socket():
                        try:
                            request(home, op="status")
                            break
                        except ConnectionRefusedError:
                            pass
                    time.sleep(.05)
                else:
                    raise RuntimeError("Disposable daemon startup timed out")
                # The first request matches a prefix. After Shift+Tab, the
                # new prefix matches the full learned key. Keep punctuation
                # in the learned value to exercise duplicate suffix removal.
                for key, value in [("Thanks for t", "he update."), ("担当は👩‍💻", "です。")]:
                    if request(home, op="learn", prefix=key, value=value) != "":
                        raise RuntimeError("Failed to seed synthetic completion")
                yield env
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    try:
                        daemon.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        daemon.kill()


if __name__ == "__main__":
    if sys.platform != "darwin":
        sys.exit("AppKit requires macOS")
    with fixture() as env:
        completed = subprocess.run(
            [BIN / "tsugu-ime", "--test-appkit", "--tab-daemon"],
            env=env, timeout=30, check=True, capture_output=True, text=True,
        )
        if "AppKit bilingual Tab probe passed" not in completed.stdout:
            sys.exit("AppKit probe did not confirm Tab acceptance")
        print("AppKit bilingual Tab probe passed")
