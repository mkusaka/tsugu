"""Black-box zenz conversion with TSUGU_ZENZ_V1 and TSUGU_ZENZ_V2 fixtures."""
import json
import os
import select
import subprocess
import tempfile
import time


def exercise(version, model, quick):
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, TSUGU_HOME=home, TSUGU_KANA_MODEL=model,
                   TSUGU_QUICK_RANK=str(int(quick)), TSUGU_LAZY_MODELS="1", RAYON_NUM_THREADS="4")
        env.pop("TSUGU_MODEL", None)
        env.pop("TSUGU_IDLE_SECONDS", None)
        with subprocess.Popen(["target/release/tsugud", "--stdio"], env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def call(op, **fields):
                request = dict(op=op, scope="fixture", language="kana", **fields)
                child.stdin.write(json.dumps(request).encode() + b"\n")
                child.stdin.flush()
                if not select.select([child.stdout], [], [], 5)[0]:
                    raise TimeoutError(f"no daemon response for {op}")
                line = child.stdout.readline()
                if not line:
                    raise RuntimeError(f"daemon exited during {op}")
                return json.loads(line)

            def loaded():
                return json.loads(call("status"))["conversion"]

            def convert(reading):
                return json.loads(call("convert", value=reading))

            def measure(label, cases):
                samples = []
                same_order = 0
                for i in range(40):
                    reading, expected = cases[i % len(cases)]
                    start = time.perf_counter_ns()
                    result = convert(reading)
                    samples.append((time.perf_counter_ns() - start) / 1e6)
                    assert result[0] == expected[0], f"unexpected first candidate for {label}"
                    assert set(expected).issubset(result), "lost dictionary candidate"
                    assert len(set(result)) == len(result), "duplicate candidate"
                    if quick:
                        assert set(result) == set(expected), "fast ranking must preserve the set"
                    same_order += result == expected
                samples.sort()
                print(f"zenz {version} quick={quick} {label} n=40 p50={samples[19]:.3f} "
                      f"p95={samples[37]:.3f} ms exact-list={same_order}/40", flush=True)

            try:
                assert not loaded()
                # The first lazy request starts model loading and must still
                # return the full, ordered dictionary result immediately.
                baseline = ["日本", "二本", "にほん"]
                assert convert("にほん") == baseline
                for _ in range(300):
                    if loaded():
                        break
                    time.sleep(.1)
                else:
                    raise AssertionError(f"zenz {version} did not load")
                measure("warm", [("にほん", baseline), ("きょう", ["今日", "京", "きょう"])])
                call("learn", prefix="にほん", value="二本")
                preferred = ["二本", "日本", "にほん"]
                measure("personal", [("にほん", preferred)])
                assert call("unload") == ""
                assert not loaded()
                assert convert("にほん") == preferred
                assert not loaded(), "explicit preference should bypass inference"
                assert call("reset") == ""
                assert convert("にほん") == baseline
                assert call("unload") == ""
                assert not loaded()
            finally:
                child.terminate()


if __name__ == "__main__":
    for version in ("V1", "V2"):
        name = f"TSUGU_ZENZ_{version}"
        if not os.environ.get(name):
            raise SystemExit(f"Set {name} to a local zenz GGUF fixture")
        for quick in (False, True):
            exercise(version, os.environ[name], quick)
