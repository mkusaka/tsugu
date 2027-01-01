"""Compare literal first-choice expectations, independent of historical observations."""
import hashlib
from pathlib import Path
import subprocess
import sys

from real_dictionary import CASES, EXTENDED, cohort, evaluate


def cohorts(root):
    def read(name, digest):
        data = (root / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("unexpected public source")
        for line in data.decode("utf-8").splitlines():
            if line and not line.startswith("#"):
                yield line.split("\t")

    def kana(text):
        return text and all("ぁ" <= ch <= "ゖ" or ch == "ー" for ch in text)

    known = {r[2] for r in cohort(CASES) + cohort(EXTENDED)}
    for row in read("dictionary_oss/evaluation.tsv",
                    "77ac93d8ae91355b172dacf8b63c2e832022eb5f79e34246097de4efb756064e"):
        if row[0] == "OK:" and row[3].startswith("Conversion ") and row[2] and kana(row[1]):
            known.add(row[1])
    cases = {"overlap": [], "additional": []}
    seen = set()
    for filename, digest in (
        ("oss.tsv", "8b1298e8eb9d62c68199696a763558d96da4a82a03a045b32480bb9480357f17"),
        ("regression.tsv", "4279c90fd2ba8d87ef4a162d304fec0b4f1f989629e5f79d7adf2c4f3a617c10"),
    ):
        for row in read("test/quality_regression_test/" + filename, digest):
            reading, expected, rule = row[1:4]
            if rule != "Conversion Expected" or not kana(reading) or reading in seen:
                continue
            seen.add(reading)
            cases["overlap" if reading in known else "additional"].append((reading, expected))
    if len(seen) != 155:
        raise ValueError("unexpected comparison size")
    return cases


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Expected MOZC_DATA MATRIX.")
    try:
        evaluate("matrix", Path(sys.argv[2]), cases=cohorts(Path(sys.argv[1])))
    except (OSError, ValueError, RuntimeError, AssertionError, subprocess.SubprocessError):
        sys.exit("Public conversion comparison incomplete.")
