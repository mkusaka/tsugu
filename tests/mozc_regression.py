"""Compare literal first-choice expectations, independent of historical observations."""
import hashlib
import os
import shutil
import tempfile
from pathlib import Path
import subprocess
import sys

from real_dictionary import CASES, EXTENDED, cohort, evaluate, replay


def cohorts(root, fragments=None):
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
            if fragments is not None and kana(reading) and expected and rule in (
                    "Conversion Match", "Conversion Not Match"):
                fragments.setdefault(reading, []).append((expected, rule == "Conversion Match"))
            if rule != "Conversion Expected" or not kana(reading) or reading in seen:
                continue
            seen.add(reading)
            cases["overlap" if reading in known else "additional"].append((reading, expected))
    if len(seen) != 155:
        raise ValueError("unexpected comparison size")
    return cases


def fragment_scores(rules, output):
    if len(rules) != len(output) or not all(output):
        raise ValueError("missing fragment output")
    accepted = {True: [], False: []}
    for checks, value in zip(rules.values(), output):
        for fragment, required in checks:
            accepted[required].append((fragment in value) == required)
    return accepted


def evaluate_fragments(matrix, rules):
    # Each independent rule is about the first committed string. In
    # particular, a forbidden substring in a lower candidate is harmless.
    if len(rules) != 81 or sum(map(len, rules.values())) != 84:
        raise ValueError("unexpected fragment comparison size")
    with tempfile.TemporaryDirectory() as home:
        shutil.copyfile(matrix, Path(home) / "dictionary.bin")
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env["TSUGU_HOME"] = home
        rows = [("fragment", i, key, "") for i, key in enumerate(rules)]
        commits, choices = replay(home, env, rows)
    ime = fragment_scores(rules, commits)
    first = fragment_scores(rules, [words[0] for words in choices])
    for required, count in [(True, 46), (False, 38)]:
        if len(ime[required]) != count:
            raise ValueError("unexpected fragment rule count")
        label = "required" if required else "forbidden"
        print(f"fragment-{label} n={count} ime-passed={sum(ime[required])} "
              f"dictionary-first-passed={sum(first[required])}")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Expected MOZC_DATA MATRIX.")
    try:
        fragments = {}
        matrix = Path(sys.argv[2])
        evaluate("matrix", matrix, cases=cohorts(Path(sys.argv[1]), fragments))
        evaluate_fragments(matrix, fragments)
    except (OSError, ValueError, RuntimeError, AssertionError, subprocess.SubprocessError):
        sys.exit("Public conversion comparison incomplete.")
