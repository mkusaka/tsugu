"""Run the real daemon against locally supplied GGUF fixtures, with no editor."""
from pathlib import Path
import json
import os
import subprocess
import tempfile
import time

with tempfile.TemporaryDirectory() as home:
    env = dict(os.environ, TSUGU_HOME=home, TSUGU_COMPLETION_MS="10000",
               RAYON_NUM_THREADS="4", TSUGU_LAZY_MODELS="1")
    env.pop("TSUGU_KANA_MODEL", None)
    env.pop("TSUGU_IDLE_SECONDS", None)
    if not env.get("TSUGU_MODEL"):
        raise SystemExit("Set TSUGU_MODEL to the Qwen fixture")
    with subprocess.Popen(["target/release/tsugud", "--stdio"], env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
        def call(op, **kwargs):
            payload = dict(op=op, scope="fixture", language="rust", **kwargs)
            child.stdin.write(json.dumps(payload) + "\n")
            child.stdin.flush()
            line = child.stdout.readline()
            if not line:
                raise RuntimeError(f"daemon stopped during {op} with status {child.wait()}")
            return json.loads(line)

        try:
            assert not json.loads(call("status"))["completion"]
            # Exercise the stdio protocol with a real lazy model available.
            # These previews can be resolved from the request itself.
            for prefix, suffix, symbols, expected in (
                ("println!(x);\n  print", ");", "", "ln!(x"),
                ("let result = task.rend", "_state();", "render_state render_scene", "er"),
            ):
                start = time.monotonic()
                assert call("preview", prefix=prefix, suffix=suffix, symbols=symbols) == expected
                print(f"Local preview before warmup in {(time.monotonic()-start)*1000:.3f} ms")
                assert not json.loads(call("status"))["completion"]
            assert call("warm") == ""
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
                subprocess.run(["rustc", *([] if os.environ.get("GITHUB_ACTIONS") == "true" else ["+ohm"]), "--crate-type", "lib", "--emit=metadata",
                                "-o", str(Path(home) / "add.rmeta"), "-"],
                               input=prefix + body + suffix, text=True, check=True)
            # Replaying the first accepted character must preserve the rest of
            # the answer. The suffix still belongs to the document.
            samples = []
            for _ in range(100):
                start = time.perf_counter_ns()
                remaining = call("complete", prefix=prefix + "a", suffix=suffix)
                samples.append((time.perf_counter_ns() - start) / 1000)
                assert "a" + remaining == body, "inconsistent continuation"
            samples.sort()
            print(f"Typed prefix replay p50={samples[49]:.1f} p95={samples[94]:.1f} µs")
            assert call("reset") == ""
            assert call("unload") == ""
            assert not json.loads(call("status"))["completion"]
        finally:
            child.terminate()
