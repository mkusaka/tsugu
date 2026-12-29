"""Create independent romaji key traces from the local kana fixture."""
from pathlib import Path
import sys

rules = {"ん": "n'", "ー": "-"}
for line in Path("crates/tsugu-input/src/romaji.txt").read_text(encoding="utf-8").splitlines():
    romaji, kana = line.split()
    if len(kana) == 1:
        rules.setdefault(kana, romaji)

for row in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
    id_, _, text, _ = row.split("\t")
    print(id_, "".join(rules[c] for c in text), sep="\t")
