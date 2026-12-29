"""Keep only Akaza dictionary keys that can occur in the evaluation readings."""
from pathlib import Path
import sys

keys = set()
for line in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
    text = line.split("\t")[2]
    keys.update(
        text[i:j]
        for i in range(len(text))
        for j in range(i + 1, len(text) + 1)
    )
with Path(sys.argv[2]).open(encoding="utf-8") as source:
    for row in source:
        if row.startswith(";;") or row.split(" ", 1)[0] in keys:
            print(row, end="")
