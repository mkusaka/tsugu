"""Generate local first-candidate traces from a UTF-8 SKK dictionary."""
from pathlib import Path
import sys

rules = {}
for line in Path("crates/tsugu-input/src/romaji.txt").read_text(encoding="utf-8").splitlines():
    romaji, kana = line.split()
    if romaji.isalpha() and len(kana) == 1:
        rules.setdefault(kana, romaji)

samples = []
for line in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
    if " /" not in line or line.startswith(";"):
        continue
    key, values = line.split(" /", 1)
    if len(key) < 2 or any(c not in rules for c in key):
        continue
    word = values.split("/")[0].split(";")[0]
    if not word or word.startswith("("):
        continue
    trace = "".join(rules[c] for c in key).capitalize() + "_"
    samples.append((trace, word))

for i, (keys, expected) in enumerate(samples[::10]):
    print(i, "skk", keys, expected, sep="\t")
