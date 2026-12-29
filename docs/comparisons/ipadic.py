"""Stream Janome 0.5.0 dictionary rows as local Mozc-style TSV.

Keep generated data private. Read the IPADIC notice shipped with Janome.
"""
from janome.sysdic import entries


def hiragana(reading):
    return "".join(
        chr(ord(c) - 0x60) if "ァ" <= c <= "ヶ" else c for c in reading
    )


for surface, left, right, cost, _, _, _, _, reading, _ in entries().values():
    if reading and reading != "*" and surface:
        print(hiragana(reading), left, right, cost, surface, sep="\t")
