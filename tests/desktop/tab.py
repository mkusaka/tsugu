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
def profile(timeout_ms):
    # A short private path keeps the Unix socket below Darwin's name limit.
    with tempfile.TemporaryDirectory(prefix="tsugu-tab-", dir="/tmp") as tmp:
        home = Path(tmp)
        (home / "completion.allow").write_text(SCOPE + "\n", encoding="utf-8")
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env.update(TSUGU_HOME=tmp, TSUGU_COMPLETION_MS=str(timeout_ms))
        yield home, env


@contextmanager
def fixture():
    with profile(3000) as (home, env):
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
                # Exercise both reaching a learned key and continuing its
                # value after one grapheme. Keep punctuation in the learned
                # value to exercise duplicate suffix removal.
                for key, value in [("Thanks for t", "he update."), ("担当は👩‍💻", "です。"),
                                   ("Good", " morning."), ("Done", ". Next."),
                                   ("Hello", ", world!"), ("Line one", "\nLine two.")]:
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


def verify_request(peer, prefix, offer=False):
    peer.settimeout(2)
    with peer.makefile("rb") as reader:
        data = json.loads(reader.readline(65536))
    expected = dict(scope=SCOPE, language="text", op="complete", prefix=prefix, suffix="。")
    if offer:
        expected = dict(scope=SCOPE, language="kana", op="offer_async", value="にほん",
                        prefix="", suffix="")
    if any(data.get(key) != value for key, value in expected.items()):
        raise RuntimeError("Unexpected cancellation probe context")


def cancel_exchange(listener, signal, offer=False):
    if offer:
        # A complete, valid response to passive precomputation must never
        # surface as the suggestion from a subsequent Space conversion.
        with listener.accept()[0] as peer:
            verify_request(peer, "", True)
            passive = json.dumps([["二本"], "受動候補"])
            peer.sendall(json.dumps(passive).encode() + b"\n")
    # Block the read in the middle of a JSON string. The worker must close
    # this socket and service the replacement well before its 10 s deadline.
    with listener.accept()[0] as peer:
        verify_request(peer, "駅😀", offer)
        peer.sendall(b'"stale')
        signal.write(b"cancel\n")
        signal.flush()
        if peer.recv(1) != b"":
            raise RuntimeError("Cancelled stream was reused")
    listener.settimeout(2)
    with listener.accept()[0] as peer:
        verify_request(peer, "海😀", offer)
        reply = json.dumps([["二本"], "日本🇯🇵"]) if offer else "です"
        peer.sendall(json.dumps(reply).encode() + b"\n")


def cancellation(offer=False):
    flag = "--offer" if offer else "--tab-cancel"
    marker = "AppKit candidate offer passed" if offer else "AppKit blocked Tab cancellation passed"
    with profile(10000) as (home, env), socket.socket(socket.AF_UNIX) as listener:
        if offer:
            for grant in ("conversion", "generation", "precompute"):
                scopes = [SCOPE] + ["org.tsugu.no-" + missing
                                    for missing in ("conversion", "generation", "precompute")
                                    if missing != grant]
                (home / (grant + ".allow")).write_text("\n".join(scopes) + "\n", encoding="utf-8")
        listener.bind(str(home / "tsugu.sock"))
        listener.listen(2)
        listener.settimeout(15)
        with subprocess.Popen(
            [BIN / "tsugu-ime", "--test-appkit", flag],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env,
        ) as probe:
            try:
                cancel_exchange(listener, probe.stdin, offer)
                output, _ = probe.communicate(timeout=5)
                if offer and b"AppKit passive offer discard passed" not in output:
                    raise RuntimeError("Passive offer discard not confirmed")
                if probe.returncode or marker.encode() not in output:
                    raise RuntimeError(f"Cancellation recovery failed for {flag}")
            finally:
                if probe.poll() is None:
                    probe.kill()
        print(marker)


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
        if "AppKit stale Tab rejection passed" not in completed.stdout:
            sys.exit("AppKit probe did not confirm stale result rejection")
        print("AppKit stale Tab rejection passed")
        print("AppKit bilingual Tab probe passed")
    cancellation()
    cancellation(offer=True)
