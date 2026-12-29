"""Run the real daemon against locally supplied GGUF fixtures, with no editor."""
from pathlib import Path
import json
import os
import subprocess
import tempfile
import time

with tempfile.TemporaryDirectory() as home:
    env = dict(os.environ, TSUGU_HOME=home, TSUGU_COMPLETION_MS="10000",
               RAYON_NUM_THREADS="4")
    if not env.get("TSUGU_MODEL"):
        raise SystemExit("Set TSUGU_MODEL to the Qwen fixture")
    with subprocess.Popen(["target/release/tsugud", "--stdio"], env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
        def call(op, **kwargs):
            payload = dict(op=op, scope="fixture", language="rust", **kwargs)
            child.stdin.write(json.dumps(payload) + "\n")
            child.stdin.flush()
            return json.loads(child.stdout.readline())

        try:
            for _ in range(300):
                if json.loads(call("status"))["completion"]:
                    break
                time.sleep(.1)
            else:
                raise AssertionError("model not ready")
            prefix = "fn add(a: i32, b: i32) -> i32 {\n    "
            suffix = "\n}\n"
            for _ in range(2):
                start = time.monotonic()
                body = call("complete", prefix=prefix, suffix=suffix)
                print(f"Completion in {time.monotonic()-start:.3f}s")
                # Only the expected arithmetic expression is eligible for compilation.
                assert body.strip() == "a + b", "unexpected model output"
                subprocess.run(["rustc", "+ohm", "--crate-type", "lib", "--emit=metadata",
                                "-o", str(Path(home) / "add.rmeta"), "-"],
                               input=prefix + body + suffix, text=True, check=True)
            assert call("reset") == ""
        finally:
            child.terminate()
