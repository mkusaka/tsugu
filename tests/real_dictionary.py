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
# A second cohort fixed before testing with the matrix. Keep the original
# benchmark unchanged for allocation and historical latency comparisons.
EXTENDED = {
    "sentences": [
        ("きょうはあめがふりそうです", "今日は雨が降りそうです"),
        ("あしたのかいぎはごごさんじからです", "明日の会議は午後三時からです"),
        ("おいそがしいところすみません", "お忙しいところすみません"),
        ("しりょうをかくにんしておきます", "資料を確認しておきます"),
        ("にもつがとどいたられんらくしてください", "荷物が届いたら連絡してください"),
        ("でんしゃがおくれているのでさきにいってください", "電車が遅れているので先に行ってください"),
        ("らいげつからあたらしいしごとをはじめます", "来月から新しい仕事を始めます"),
        ("つぎのえきでのりかえてください", "次の駅で乗り換えてください"),
    ],
    "engineering": [
        ("へんこうないようをかくにんしました", "変更内容を確認しました"),
        ("じっこうじかんをたんしゅくする", "実行時間を短縮する"),
        ("にゅうりょくちをけんしょうする", "入力値を検証する"),
        ("へいれつしょりをゆうこうにする", "並列処理を有効にする"),
        ("せつぞくがきれたばあいはさいしこうする", "接続が切れた場合は再試行する"),
        ("しようへんこうのえいきょうをしらべる", "仕様変更の影響を調べる"),
        ("さいげんてじゅんをきろくする", "再現手順を記録する"),
        ("えらーめっせーじをひょうじする", "エラーメッセージを表示する"),
    ],
    "mixed": [
        ("mainにへんこうをはんえいする", "mainに変更を反映する"),
        ("src/lib.rsをへんしゅうする", "src/lib.rsを編集する"),
        ("UTF-8でもじれつをほぞんする", "UTF-8で文字列を保存する"),
        ("CIのじっこうけっかをかくにんする", "CIの実行結果を確認する"),
        ("SQLiteのせつぞくをとじる", "SQLiteの接続を閉じる"),
        ("read_fileをよびだす", "read_fileを呼び出す"),
        ("HTTPのすてーたすこーどをかえす", "HTTPのステータスコードを返す"),
        ("GitHubのつうちをかくにんする", "GitHubの通知を確認する"),
    ],
}


def cohort(cases):
    return [(group, i, reading, target) for group, examples in cases.items()
            for i, (reading, target) in enumerate(examples, 1)]


ROWS = cohort(CASES)


def candidates(home, env, rows=ROWS):
    times, results = [], []
    with subprocess.Popen([BIN / "tsugud", "--stdio"], env=env, cwd=home,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        try:
            for trial in range(6):
                for index, (_, _, reading, _) in enumerate(rows):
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


def profile_run(home, env, version, size, run):
    metrics = dict(format=version, dictionary_bytes=size, run=run)
    program = BIN / "examples" / "dictionary_profile"
    with subprocess.Popen([program], cwd=home, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        try:
            payload = "".join(row[2] + "\n" for row in ROWS) + "\n"
            child.stdin.write(payload.encode())
            child.stdin.flush()
            for stage in ("before", "open", "warm"):
                if not select.select([child.stdout], [], [], 60)[0]:
                    raise TimeoutError("missing RSS checkpoint")
                if child.stdout.readline().strip() != stage.encode():
                    raise RuntimeError("unexpected dictionary profile checkpoint")
                # Both BSD and GNU ps report rss in KiB. The child blocks at
                # this stage while we sample, outside all timed regions.
                rss = subprocess.check_output(
                    ["ps", "-p", str(child.pid), "-o", "rss="], timeout=5)
                metrics[f"{stage}_rss_kib"] = int(rss)
                child.stdin.write(b"\n")
                child.stdin.flush()
            output, _ = child.communicate(timeout=10)
        finally:
            if child.poll() is None:
                child.kill()
        if child.returncode:
            raise RuntimeError("dictionary profile worker failed")
    lines = output.splitlines()
    if len(lines) != 2 + 5 * len(ROWS):
        raise RuntimeError("missing dictionary measurements")
    metrics["open_ns"] = int(lines[0])
    samples = [list(map(int, line.split())) for line in lines[1:]]
    if any(len(sample) != 3 for sample in samples):
        raise RuntimeError("invalid timing sample")
    metrics["warm_count"] = len(samples) - 1
    for column, name in enumerate(("prefix", "convert", "commit")):
        metrics[f"first_{name}_ns"] = samples[0][column]
        warm = sorted(row[column] for row in samples[1:])
        for p in (50, 95, 99):
            metrics[f"warm_{name}_p{p}_ns"] = warm[math.ceil(p * len(warm) / 100) - 1]
    print(json.dumps(metrics, sort_keys=True), flush=True)


def gate_quality(committed, first, available, preserved):
    if (committed, first, available, preserved) != (len(ROWS), len(ROWS), len(ROWS), len(CASES["mixed"])):
        raise SystemExit("Pinned matrix quality fell below a required score.")


def gate_extended(rows, commits, choices):
    # Compare individual rows. Resolving a known ambiguity must not mask a
    # new regression elsewhere. The configured replay checks main separately.
    if len(rows) != len(commits) or len(rows) != len(choices):
        raise SystemExit("Missing extended matrix results.")
    for (group, number, _, target), commit, ranked in zip(rows, commits, choices):
        numeral = (group, number) == ("sentences", 2)
        literal = (group, number) == ("mixed", 1)
        if (target not in ranked or (not numeral and ranked[0] != target)
                or (not numeral and not literal and commit != target)):
            raise SystemExit(f"Extended matrix regression in {group} {number:02}.")


def evaluate(label, source, profile=False, gate=False, cases=CASES):
    rows = cohort(cases)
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
            if profile or gate:
                pinned = {
                    "plain": "8c73fa4f124081d8bed116d446c96a071201bb9a51749fa22f90d060bdc82b7f",
                    "matrix": "f8436e75eadf6e39be3b5c46db180c36ff376c0ec38c987f55b149b4e90aa493",
                }
                if digest.hexdigest() != pinned[label]:
                    raise ValueError("expected the documented public dictionary build")
            if profile:
                for run in range(1, 4):
                    profile_run(home, env, version[-1], path.stat().st_size, run)
                return
            print(label, "sha256=" + digest.hexdigest())
        else:
            print(label)
        # Space starts conversion. Return confirms. The second Return delimits rows.
        keys = "".join(reading + " \n\n" for _, _, reading, _ in rows)
        commits = subprocess.check_output([BIN / "tsugu", "ime"], env=env, timeout=30,
                                          input=keys.encode()).decode().splitlines()
        if len(commits) != len(rows):
            raise AssertionError("unexpected number of IME commits")
        choices = candidates(home, env, rows)
        for group in [*cases, "total"]:
            indices = [i for i, row in enumerate(rows) if group in (row[0], "total")]
            missed = [i for i in indices if commits[i] != rows[i][3]]
            first = sum(choices[i][0] == rows[i][3] for i in indices)
            available = sum(rows[i][3] in choices[i] for i in indices)
            print(f"{group} n={len(indices)} ime={len(indices)-len(missed)} "
                  f"dictionary-first={first} dictionary-top8={available}")
            if group == "total":
                totals = (len(indices) - len(missed), first, available)
            else:
                print("missed IDs", ",".join(f"{rows[i][1]:02}" for i in missed) or "-")
        preserved = 0
        for commit, (group, _, reading, _) in zip(commits, rows):
            if group == "mixed":
                identifier = "".join(takewhile(str.isascii, reading))
                preserved += commit.startswith(identifier)
        if "mixed" in cases:
            print(f"verbatim identifiers={preserved}/{len(cases['mixed'])}", flush=True)
        if cases is EXTENDED:
            # Never alter the unconfigured score. Replay every row with a
            # single opt-in word and verify that only the intended token changes.
            (Path(home) / "literal-words.txt").write_text("main\n", encoding="utf-8")
            configured = subprocess.check_output([BIN / "tsugu", "ime"], env=env, timeout=30,
                                                 input=keys.encode()).decode().splitlines()
            if len(configured) != len(rows):
                raise AssertionError("unexpected number of configured commits")
            hits = 0
            for old, new, (_, _, reading, target) in zip(commits, configured, rows):
                if reading.startswith("main"):
                    if new != target:
                        raise AssertionError("literal token or following conversion changed")
                elif old != new:
                    raise AssertionError("profile changed unrelated input")
                hits += new == target
            print(f"configured ime={hits}/{len(rows)}", flush=True)
            if gate:
                gate_extended(rows, commits, choices)
        elif gate:
            gate_quality(*totals, preserved)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plain", type=Path)
    parser.add_argument("--matrix", required=True, type=Path)
    parser.add_argument("--profile", action="store_true",
                        help="emit numeric JSON for the pinned compiled dictionaries only")
    parser.add_argument("--gate", action="store_true",
                        help="enforce the pinned matrix quality floors independently of timing")
    parser.add_argument("--extended", action="store_true",
                        help="report longer sentences separately from the 36-case baseline")
    args = parser.parse_args()
    if args.extended:
        if args.profile or args.plain:
            parser.error("--extended does not support --profile or --plain")
        evaluate("matrix", args.matrix, gate=args.gate, cases=EXTENDED)
        return
    if args.gate:
        if args.profile or args.plain:
            parser.error("--gate requires --matrix alone")
        evaluate("matrix", args.matrix, gate=True)
        return
    if not args.profile:
        evaluate("sample", None)
    if args.plain:
        evaluate("plain", args.plain, args.profile)
    evaluate("matrix", args.matrix, args.profile)


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, RuntimeError, AssertionError) as error:
        # Public runners must never echo a local asset path or worker output.
        raise SystemExit(f"Dictionary probe failed ({type(error).__name__}). "
                         "Check the release build, input checksums and ps availability.") from None
