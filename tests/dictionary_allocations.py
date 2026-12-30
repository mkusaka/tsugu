"""Count full conversion heap requests, excluding warm-up and dictionary loading.

Build with cargo +ohm build --release --locked -p tsugu-input --example dictionary_allocations
and run python3 tests/dictionary_allocations.py --matrix "$work/matrix.bin".
See docs/dictionary-evaluation.md for the public matrix build instructions.

Each JSON row reports totals for one warmed 42-reading pass. Allocations
include zeroed requests. Reallocations count separately. Requested bytes
sum original allocations and full new sizes on resize, even in place.
These figures cover the complete convert call, including owned strings.
Measure peak resident memory separately. Compare builds using the same
platform, allocator and compiler. The worker requires identical results
and counts across three passes within each run.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

from real_dictionary import BIN, ROWS

MATRIX = "f8436e75eadf6e39be3b5c46db180c36ff376c0ec38c987f55b149b4e90aa493"
LONG = (
    "きょうのあさしんぶんをよんでからいつものかいぎにさんかした",
    "らいしゅうのかいぎでしりょうをかくにんしてよていをへんこうする",
    "えきまであるいてやまにのぼってからしゃしんをとります",
    "RustでしょりじかんをそくていしてからGitHubにほうこくする",
    "JSONをかいせきしてHTTPのへっだーをかくにんする",
    "のーとにかんじをかいてほんをよみながらおんがくをきく",
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matrix", type=Path, required=True)
    args = parser.parse_args()
    digest = hashlib.sha256()
    with args.matrix.open("rb") as src:
        for chunk in iter(lambda: src.read(1 << 20), b""):
            digest.update(chunk)
    if digest.hexdigest() != MATRIX:
        raise SystemExit("Unexpected matrix digest.")
    readings = [row[2] for row in ROWS] + list(LONG)
    data = ("\n".join(readings) + "\n").encode()
    result = subprocess.run([BIN / "examples" / "dictionary_allocations", args.matrix],
                            input=data, capture_output=True, timeout=120, check=True)
    lines = result.stdout.splitlines()
    if len(lines) != 9:
        raise SystemExit("Incomplete allocation benchmark.")
    for i, n in enumerate((1, 8, 16)):
        samples = [list(map(int, line.split())) for line in lines[3*i:3*i+3]]
        if any(row[:2] != [n, p] or len(row) != 5 or row[2] <= 0
               for p, row in enumerate(samples, 1)):
            raise SystemExit("Invalid allocation benchmark.")
        if any(row[2:] != samples[0][2:] for row in samples):
            raise SystemExit("Allocation counts changed between warmed passes.")
        allocs, reallocs, size = samples[0][2:]
        print(json.dumps(dict(rows=len(readings), passes=len(samples), candidates=n,
                              allocations=allocs, reallocations=reallocs,
                              requested_bytes=size), sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise SystemExit(f"Allocation benchmark failed ({type(error).__name__}).") from None
