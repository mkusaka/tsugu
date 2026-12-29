"""Optional synthetic conversion probe. See docs/dictionary-evaluation.md for compilation."""
import argparse
import hashlib
from itertools import takewhile
import json
import math
import os
from pathlib import Path
import select
import shutil
import subprocess
import tempfile
import time

BIN = (Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release").resolve()

# Fixtures fixed independently of downloaded entries. Never print model or dictionary text.
CASES = {
    "daily": [
        ("あさのさんぽ", "朝の散歩"),
        ("よていをへんこうする", "予定を変更する"),
        ("きのうのよる", "昨日の夜"),
        ("あめがふっている", "雨が降っている"),
        ("にもつをおくる", "荷物を送る"),
        ("しごとがおわった", "仕事が終わった"),
        ("えきまであるく", "駅まで歩く"),
        ("へんじをまっています", "返事を待っています"),
        ("らいしゅうのかいぎ", "来週の会議"),
        ("じゅうしょをおしえてください", "住所を教えてください"),
        ("しゃしんをとる", "写真を撮る"),
        ("でんわをかける", "電話をかける"),
    ],
    "technical": [
        ("せっていをほぞんする", "設定を保存する"),
        ("にんしょうじょうほう", "認証情報"),
        ("へんすうめいをかえる", "変数名を変える"),
        ("どうさをけんしょうする", "動作を検証する"),
        ("こうかいかぎ", "公開鍵"),
        ("こうしんりれき", "更新履歴"),
        ("けんさくけっかをひょうじする", "検索結果を表示する"),
        ("しょりじかんをそくていする", "処理時間を測定する"),
        ("きおくりょういき", "記憶領域"),
        ("しようしょをよむ", "仕様書を読む"),
        ("せつぞくをきる", "接続を切る"),
        ("いじょうしゅうりょう", "異常終了"),
    ],
    "mixed": [
        ("Rustのばーじょん", "Rustのバージョン"),
        ("APIをこうかいする", "APIを公開する"),
        ("UIをせっけいする", "UIを設計する"),
        ("READMEのこうしん", "READMEの更新"),
        ("GitHubにほうこくする", "GitHubに報告する"),
        ("foo_barのていぎ", "foo_barの定義"),
        ("Vec::newをつかう", "Vec::newを使う"),
        ("Cargo.tomlをへんしゅうする", "Cargo.tomlを編集する"),
        ("JSONをかいせきする", "JSONを解析する"),
        ("SQLのじっこうけいかく", "SQLの実行計画"),
        ("HTTPのへっだー", "HTTPのヘッダー"),
        ("macOSのにゅうりょく", "macOSの入力"),
    ],
}
ROWS = [(group, i, reading, target) for group, cases in CASES.items()
        for i, (reading, target) in enumerate(cases, 1)]


def candidates(home, env):
    times, results = [], []
    with subprocess.Popen([BIN / "tsugud", "--stdio"], env=env, cwd=home,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        try:
            for trial in range(6):
                for index, (_, _, reading, _) in enumerate(ROWS):
                    request = dict(scope="fixture", language="kana", op="convert", value=reading)
                    start = time.perf_counter_ns()
                    child.stdin.write(json.dumps(request).encode() + b"\n")
                    child.stdin.flush()
                    if not select.select([child.stdout], [], [], 10)[0]:
                        raise TimeoutError("dictionary conversion timed out")
                    words = json.loads(json.loads(child.stdout.readline()))
                    elapsed = (time.perf_counter_ns() - start) / 1e6
                    if not isinstance(words, list) or not 1 <= len(words) <= 8:
                        raise AssertionError("invalid dictionary reply")
                    if trial == 0:
                        results.append(words)
                    else:
                        if results[index] != words:
                            raise AssertionError("candidate order changed across trials")
                        times.append(elapsed)
        finally:
            child.terminate()
    times.sort()
    print(f"warm round trips n={len(times)} p50={times[len(times)//2-1]:.3f} "
          f"p95={times[math.ceil(.95*len(times))-1]:.3f} ms")
    return results


def evaluate(label, source):
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env["TSUGU_HOME"] = home
        if source:
            path = Path(home) / "dictionary.bin"
            shutil.copyfile(source, path)
            digest = hashlib.sha256()
            with path.open("rb") as binary:
                version = binary.read(5)
                expected = b"TSGD\x02" if label == "matrix" else b"TSGD\x01"
                if version != expected:
                    raise ValueError(f"wrong dictionary format for {label}")
                digest.update(version)
                for chunk in iter(lambda: binary.read(1 << 20), b""):
                    digest.update(chunk)
            print(label, "sha256=" + digest.hexdigest())
        else:
            print(label)
        # Space starts conversion. Return confirms. The second Return delimits rows.
        keys = "".join(reading + " \n\n" for _, _, reading, _ in ROWS)
        commits = subprocess.check_output([BIN / "tsugu", "ime"], env=env, timeout=30,
                                          input=keys.encode()).decode().splitlines()
        if len(commits) != len(ROWS):
            raise AssertionError("unexpected number of IME commits")
        choices = candidates(home, env)
        for group in [*CASES, "total"]:
            indices = [i for i, row in enumerate(ROWS) if group in (row[0], "total")]
            missed = [i for i in indices if commits[i] != ROWS[i][3]]
            first = sum(choices[i][0] == ROWS[i][3] for i in indices)
            available = sum(ROWS[i][3] in choices[i] for i in indices)
            print(f"{group} n={len(indices)} ime={len(indices)-len(missed)} "
                  f"dictionary-first={first} dictionary-top8={available}")
            if group != "total":
                print("missed IDs", ",".join(f"{ROWS[i][1]:02}" for i in missed) or "-")
        preserved = 0
        for commit, (group, _, reading, _) in zip(commits, ROWS):
            if group == "mixed":
                identifier = "".join(takewhile(str.isascii, reading))
                preserved += commit.startswith(identifier)
        print(f"verbatim identifiers={preserved}/{len(CASES['mixed'])}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plain", type=Path)
    parser.add_argument("--matrix", required=True, type=Path)
    args = parser.parse_args()
    evaluate("sample", None)
    if args.plain:
        evaluate("plain", args.plain)
    evaluate("matrix", args.matrix)


if __name__ == "__main__":
    main()
