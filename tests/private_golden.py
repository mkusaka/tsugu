"""Local, content-free regression summaries. See docs/private-golden.md."""
import json
import os
import re
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/release"
LIMIT = 2 * 1024 * 1024
KINDS = ("ime", "skk", "typo", "text", "code", "reconvert")
SAMPLES = [
    {"kind": "ime", "keys": "nihongo \n", "expected": "日本語"},
    {"kind": "skk", "keys": "KaKu\n", "expected": "書く"},
    {"kind": "typo", "prefix": "nihogno", "learn": "nihongo", "value": "日本語", "expected": "日本語"},
    {"kind": "text", "prefix": "Tha", "suffix": ".", "learn": "Thanks",
     "value": " for reviewing.", "expected": "nks for reviewing"},
    {"kind": "code", "language": "rust", "prefix": "println!(x);\n  print",
     "suffix": ");", "expected": "ln!(x"},
    {"kind": "reconvert", "selection": "今日は日本語です", "reading": "きょうはにほんごです",
     "moves": "RD", "expected": "京は日本語です"},
]


def require(condition):
    if not condition:
        raise ValueError()


def corpus_path(path):
    require(path.is_absolute() and path.name and not path.parent.is_symlink())
    parent = path.parent.resolve(strict=True)
    require(parent != ROOT and ROOT not in parent.parents)
    meta = parent.stat()
    require(stat.S_ISDIR(meta.st_mode) and meta.st_uid == os.getuid()
            and stat.S_IMODE(meta.st_mode) == 0o700)
    return parent / path.name


def encode(row):
    return json.dumps(row, ensure_ascii=False, allow_nan=False).encode() + b"\n"


def initialize(path):
    path = corpus_path(path)
    with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as output:
        output.writelines(map(encode, SAMPLES))


def unique(fields):
    require(len(dict(fields)) == len(fields))
    return dict(fields)


def validate(row):
    require(isinstance(row, dict) and row.get("kind") in KINDS)
    require(all(isinstance(v, str) and "\0" not in v for v in row.values()))
    required = {"kind", "expected"}
    optional = set()
    kind = row["kind"]
    if kind == "reconvert":
        required.update(("selection", "reading"))
        optional.update(("dictionary", "moves"))
        require(0 < len(row["selection"].encode("utf-16-le")) <= 256 and row["reading"])
        require(re.fullmatch("[LRUD]{0,64}", row.get("moves", "")))
    elif kind in ("ime", "skk"):
        required.add("keys")
        optional.add("dictionary")
        if kind == "ime" and "literals" in row:
            optional.add("literals")
            words = row["literals"].splitlines()
            require(words and all(1 <= len(w) <= 64 and w.isascii() and w.isalpha()
                                  and w.islower() for w in words))
        require(bool(row.get("keys")))
    else:
        required.add("prefix")
        require(bool(row.get("prefix", "").strip()))
        if kind == "typo" or "learn" in row or "value" in row:
            required.update(("learn", "value"))
            require(bool(row.get("learn", "").strip()) and bool(row.get("value")))
        if kind != "typo":
            optional.add("suffix")
        if kind == "code":
            optional.update(("operation", "symbols"))
            require(row.get("operation", "complete") in ("preview", "complete"))
            if "symbols" in row:
                symbols = row["symbols"].split(" ")
                require(len(symbols) <= 32 and all(
                    re.fullmatch(r"[a-zA-Z_$][a-zA-Z0-9_$]{0,63}", name) for name in symbols))
            required.add("language")
            require(bool(row.get("language", "").strip()))
    require(required <= row.keys() <= required | optional)
    limits = {"language": 128, "dictionary": 32768, "keys": 4096, "expected": 16384}
    for key, text in row.items():
        require(len(text.encode()) <= limits.get(key, 8192))
    return row


def load(path):
    path = corpus_path(path)
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as source:
        meta = os.fstat(source.fileno())
        require(stat.S_ISREG(meta.st_mode) and meta.st_uid == os.getuid() and meta.st_nlink == 1)
        require(stat.S_IMODE(meta.st_mode) in (0o400, 0o600) and meta.st_size <= LIMIT)
        data = source.read(LIMIT + 1)
    require(len(data) <= LIMIT)
    lines = data.decode("utf-8").split("\n")
    if lines[-1] == "":
        lines.pop()
    require(1 <= len(lines) <= 500)
    return [validate(json.loads(line, object_pairs_hook=unique)) for line in lines]


def replay(row, scratch):
    # No inherited daemon address, user configuration, model path or log level.
    # Each process gets a fresh directory, including the temporary SQLite files.
    with tempfile.TemporaryDirectory(dir=scratch) as home:
        def run(binary, arg, payload):
            env = dict(HOME=home, TSUGU_HOME=home, TMPDIR=home, RAYON_NUM_THREADS="1")
            return subprocess.run([BIN / binary, arg], input=payload, env=env, cwd=home,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  check=True, timeout=10).stdout

        kind = row["kind"]
        if kind in ("ime", "skk", "reconvert"):
            if "dictionary" in row:
                Path(home, "dictionary.skk").write_bytes(row["dictionary"].encode())
            if kind == "reconvert":
                case = {k: v for k, v in row.items() if k not in ("kind", "dictionary")}
                result = json.loads(run("tsugu", "check-reconversion", encode(case)))
                require(type(result) is bool)
                return result
            if "literals" in row:
                Path(home, "literal-words.txt").write_bytes(row["literals"].encode())
            actual = run("tsugu", kind, row["keys"].encode()).decode()
        else:
            common = {"scope": "fixture", "language": row.get("language", "kana" if kind == "typo" else "text")}
            frames = []
            if "learn" in row:
                frames.append(encode(dict(common, op="learn", prefix=row["learn"], value=row["value"])))
            op = "correct" if kind == "typo" else row.get("operation", "complete")
            request = dict(common, op=op, prefix=row["prefix"], suffix=row.get("suffix", ""))
            if "symbols" in row:
                request["symbols"] = row["symbols"]
            frames.append(encode(request))
            require(all(len(frame) <= 65536 for frame in frames))
            replies = run("tsugud", "--stdio", b"".join(frames)).splitlines()
            require(len(replies) == len(frames))
            if len(replies) == 2:
                require(json.loads(replies[0]) == "")
            actual = json.loads(replies[-1])
            require(isinstance(actual, str))
        return actual == row["expected"]


def evaluate(path):
    rows = load(path)
    counts = {kind: {"total": 0, "passed": 0} for kind in KINDS}
    for row in rows:
        score = counts[row["kind"]]
        score["total"] += 1
        score["passed"] += int(replay(row, path.parent))
    return counts


def rejected(action):
    try:
        action()
    except (ValueError, OSError):
        return
    raise AssertionError()


def self_test():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        path = root / "sample.jsonl"
        initialize(path)
        rejected(lambda: initialize(path))
        require(load(path) == SAMPLES)
        with path.open("ab") as output:
            output.write(encode(dict(kind="ime", keys="a \n", dictionary="あ /亜/\n", expected="亜")))
            output.write(encode(dict(kind="ime", keys="mainに", literals="main", expected="mainに")))
            output.write(encode(dict(kind="ime", keys="mainに", expected="まいんに")))
            output.write(encode(dict(kind="text", prefix="Thanks", expected="")))
            for op in ("preview", "complete"):
                output.write(encode(dict(kind="code", language="typescriptreact", operation=op,
                    prefix="<UserProf", suffix="Card />", symbols="UserProfileCard UserProfileList",
                    expected="ile")))
            output.write(encode(dict(kind="code", language="typescriptreact", operation="preview",
                prefix="<UserProf", suffix="Card />", expected="")))
            output.write(encode(dict(kind="ime", keys="x", expected="intentional mismatch")))
            output.write(encode({**SAMPLES[5], "reading": "incorrect"}))
            output.write(encode({**SAMPLES[5], "expected": "incorrect"}))
            output.write(encode(dict(kind="reconvert", selection="𠮷", reading="よし",
                                     dictionary="よし /𠮷/\n", expected="𠮷")))
        results = evaluate(path)
        require(results["reconvert"] == {"total": 4, "passed": 2})
        require(results["ime"] == {"total": 5, "passed": 4})
        require(results["text"] == {"total": 2, "passed": 2})
        require(results["code"] == {"total": 4, "passed": 4})
        for kind in ("skk", "typo"):
            require(results[kind] == {"total": 1, "passed": 1})
        link = root / "link"
        link.symlink_to(path)
        rejected(lambda: load(link))
        rejected(lambda: corpus_path(ROOT / "tests" / "private.jsonl"))
        path.chmod(0o644)
        rejected(lambda: load(path))
        path.chmod(0o600)
        for bad in [b"", b"\xff", b"{}\n", b" " * (LIMIT + 1), encode(SAMPLES[0]) * 501,
                    b'{"kind":"ime","keys":"a","keys":"b","expected":"x"}',
                    encode({**SAMPLES[5], "moves": "D" * 65}),
                    encode({**SAMPLES[5], "moves": "X"}),
                    encode({**SAMPLES[5], "selection": "😀" * 65}),
                    encode({**SAMPLES[5], "reading": ""}),
                    encode({**SAMPLES[4], "operation": "learn"}),
                    encode({**SAMPLES[3], "symbols": "render"}),
                    encode({**SAMPLES[4], "symbols": "file/name"}),
                    encode({**SAMPLES[4], "symbols": "a" * 65}),
                    encode({**SAMPLES[4], "symbols": "a " * 32 + "b"}),
                    encode({**SAMPLES[0], "literals": "not a token"}),
                    encode({**SAMPLES[1], "literals": "main"}),
                    encode({**SAMPLES[0], "path": "private"}), encode({"kind": "reset"}),
                    encode({**SAMPLES[1], "keys": 1}), encode({**SAMPLES[2], "value": ""})]:
            path.write_bytes(bad)
            rejected(lambda: load(path))
    print("Private golden runner synthetic checks passed.")


def main():
    args = sys.argv[1:]
    if args in ([], ["--self-test"]):
        self_test()
        return 0
    require(args in (["--init"], ["--private"]))
    path = corpus_path(Path(os.environ.get("TSUGU_GOLDEN", "")))
    if args == ["--init"]:
        initialize(path)
        print("Created a private synthetic starter file.")
        return 0
    counts = evaluate(path)
    print(json.dumps(counts, sort_keys=True))
    return int(any(item["total"] != item["passed"] for item in counts.values()))


if __name__ == "__main__":
    os.umask(0o077)
    try:
        sys.exit(main())
    except (Exception, KeyboardInterrupt):
        # Error messages, tracebacks and command arguments may expose private data.
        print("Golden check incomplete. Review the private file and release binaries.", file=sys.stderr)
        sys.exit(2)
