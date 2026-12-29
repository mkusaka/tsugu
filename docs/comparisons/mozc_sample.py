"""Create local TSV inputs from Mozc's published evaluation observations."""
from pathlib import Path
import sys

seen = set()
for row in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
    fields = row.split("\t")
    if len(fields) < 5 or fields[0] != "OK:" or not fields[3].startswith("Conversion "):
        continue
    reading, observed = fields[1:3]
    if reading in seen or not observed or not all("ぁ" <= c <= "ゖ" or c == "ー" for c in reading):
        continue
    seen.add(reading)
    print(len(seen), "standard", reading, observed, sep="\t")
    if len(seen) == 256:
        break
