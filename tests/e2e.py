"""Black-box release tests. Only generated, disposable data is used."""
import concurrent.futures
import json
import os
from pathlib import Path
import select
import socket
import statistics
import subprocess
import tempfile
import time
import unittest

STDIO = os.environ.get("TSUGU_STDIO") == "1"
BIN = Path("target") / os.environ.get("PROFILE", "release")


class EndToEnd(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.env = {**os.environ, "TSUGU_HOME": tmp.name,
                    "TSUGU_MODEL": str(self.home / "invalid"),
                    "TSUGU_KANA_MODEL": str(self.home / "invalid")}
        (self.home / "invalid").write_bytes(b"GGUF")
        self.path = str(self.home / "tsugu.sock")
        self.start()

    def start(self):
        self.proc = subprocess.Popen([BIN / "tsugud"] + (["--stdio"] if STDIO else []), env=self.env,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL)
        self.addCleanup(self.stop)
        for _ in range(300):
            self.assertIsNone(self.proc.poll())
            try:
                if self.ask() == "":
                    return
            except OSError:
                pass
            time.sleep(.01)
        self.fail("server did not start")

    def stop(self):
        self.proc.kill()
        self.proc.wait(timeout=3)
        self.proc.stdin.close()
        self.proc.stdout.close()

    def raw(self, data):
        if STDIO:
            self.proc.stdin.write(data)
            self.proc.stdin.flush()
            return self.proc.stdout.readline()
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(3)
            s.connect(self.path)
            s.sendall(data)
            with s.makefile("rb") as f:
                return f.readline()

    def ask(self, op="complete", scope="editor", language="rust", prefix="probe", **kw):
        req = dict(op=op, scope=scope, language=language, prefix=prefix, **kw)
        return json.loads(self.raw(json.dumps(req).encode() + b"\n"))

    def cli(self, text, *args):
        return subprocess.check_output([BIN / "tsugu", *args], input=text.encode(),
                                       env=self.env, timeout=4).decode()

    def test_preview_shares_history_and_respects_suffix_and_reset(self):
        self.ask("learn", value="日本語です。")
        self.assertEqual(self.ask("preview", suffix="です。"), "日本語")
        self.assertEqual(self.ask("preview", suffix="です。続き"), "日本語")
        self.assertEqual(self.ask("complete", suffix="日本語です。続き"), "")
        self.assertEqual(self.ask("preview", scope="other"), "")
        self.assertEqual(self.ask("preview", language="text"), "")
        self.assertEqual(self.ask("complete"), "日本語です。")
        self.ask("reset")
        self.assertEqual(self.ask("preview"), "")

    def test_resume_prose_across_restart(self):
        for key, value, typed, suffix, expected in [
            ("本日のPR", "を確認しました。", "を確認", "。次に", "しました"),
            ("Thanks", " for reviewing.", " for ", ". Next", "reviewing"),
        ]:
            fields = dict(language="text", prefix=key + typed, suffix=suffix)
            self.ask("learn", language="text", prefix=key, value=value)
            self.stop()
            self.start()
            for op in ("preview", "complete"):
                self.assertEqual(self.ask(op, **fields), expected)
                self.assertEqual(self.ask(op, scope="other", **fields), "")
            self.ask("reset", language="text")
            self.assertEqual(self.ask("preview", **fields), "")

    def test_literal_words_are_exact_and_profile_local(self):
        path = self.home / "literal-words.txt"
        self.assertEqual(self.cli("mainに", "ime"), "まいんに")
        path.write_text("main\ninvalid entry\n", encoding="utf-8")
        self.assertEqual(self.cli("mainに", "ime"), "mainに")
        self.assertEqual(self.cli("mainichi", "ime"), "まいにち")
        self.assertEqual(self.cli("main", "skk"), "まいん")
        path.rename(self.home / "other")
        path.symlink_to(self.home / "other")
        self.assertEqual(self.cli("main", "ime"), "まいん")

    def test_partial_prose_with_following_sentence(self):
        cases = [
            ("前の連絡です。", "PRを確認", "しました。CIが通ればmergeできます。", "次の議題です。"),
            ("前の連絡です。", "定例会", "は明日です。会議室を予約します。", "次の議題です。"),
            ("「了解しました。」", "それでは", "会議を始めます。", "別の議題です。"),
            ("『連絡は「明日？」』", "次回", "は明後日です。会議室を予約します。", "追記です。"),
            ("First topic. ", "Thanks", " for the sample. I will review it.", " Second topic."),
        ]
        for prior, key, value, after in cases:
            self.ask("learn", language="text", prefix=key, value=value)
            # The final punctuation and the following sentence are already
            # in the document. Type through the first sentence one step at a time.
            suffix = value[-1] + after
            for i in range(len(value)):
                with self.subTest(key=key, accepted=i):
                    prefix = prior + key + value[:i]
                    op = "preview" if i % 2 == 0 else "complete"
                    text = self.ask(op, language="text", prefix=prefix, suffix=suffix)
                    self.assertEqual(prefix + text + suffix, prior + key + value + after)
            self.assertEqual(self.ask("preview", language="text", scope="elsewhere",
                                      prefix=prior + key, suffix=suffix), "")

    def test_repeated_punctuation_inside_prose(self):
        for key, value in [
            ("議題", "が決まりました。次回に続きます。"),
            ("Status", " is green. Ready to ship."),
        ]:
            self.ask("learn", language="text", prefix=key, value=value)
            for i in range(len(value)):
                with self.subTest(key=key, accepted=i):
                    prefix = key + value[:i]
                    text = self.ask("preview", language="text", prefix=prefix, suffix=value[-1])
                    self.assertEqual(prefix + text + value[-1], key + value)

    def test_rank_outcomes_separate_fallback_from_personal_choice(self):
        with tempfile.TemporaryDirectory() as home:
            env = dict(self.env, TSUGU_HOME=home)
            request = dict(scope="trial", language="kana", op="convert", value="にほん")
            learn = dict(request, op="learn", prefix="にほん", value="二本")
            frames = [request, learn, request, dict(request, scope="other")]
            replies = subprocess.check_output(
                [BIN / "tsugud", "--stdio", "--rank-outcomes"], env=env, timeout=10,
                input=b"".join(json.dumps(row).encode() + b"\n" for row in frames))
            rows = [json.loads(line) for line in replies.splitlines()]
            self.assertEqual([kind for kind, _ in rows], ["fallback", "other", "learned", "fallback"])
            self.assertEqual(rows[0], rows[3])
            self.assertEqual(json.loads(rows[2][1])[0], "二本")

    def test_input(self):
        for mode, text in [("ime", "nihongo"), ("skk", "Nihongo")]:
            self.assertEqual(self.cli(text + " \n", mode), "日本語")
        self.assertEqual(self.cli("ka\x08ki", "ime"), "き")
        self.assertEqual(self.cli("🙂kana", "ime"), "🙂かな")

    def test_backspace_whole_cluster(self):
        for cluster in ("👩🏽‍💻", "🇯🇵", "ka\u3099", "1️⃣", "✈️"):
            with self.subTest(cluster=cluster):
                self.assertEqual(self.cli("ma" + cluster + "\x08ki", "ime"), "まき")

    def test_rejected_frame_never_learns(self):
        # All limits count bytes, including multi-byte characters.
        for field, over in {
            "scope": "x"*513, "language": "x"*129, "context": "字"*342,
            "prefix": "x"*32769, "suffix": "x"*16385, "symbols": "x"*4097,
            "value": "x"*8193,
        }.items():
            with self.subTest(field=field):
                fields = {"value": "rejected", field: over}
                self.assertIsNone(self.ask("learn", **fields))
                self.assertEqual(self.ask("export"), "[]")

    def test_unrecognized_field_never_learns(self):
        # A malformed request closes the one-shot socket. The persistent
        # stdio transport emits a null frame so the next call stays aligned.
        frame = dict(op="learn", scope="editor", language="rust", prefix="probe",
                     value="rejected", unexpected="field")
        response = self.raw(json.dumps(frame).encode() + b"\n")
        self.assertEqual(response, b"null\n" if STDIO else b"")
        self.assertEqual(self.ask("export"), "[]")

    def test_reset_preserves_other_scopes_after_restart(self):
        for scope in ("first", "second"):
            self.ask("learn", scope=scope, value=scope)
            self.ask("learn", scope=scope, context="topic", value=scope)
        self.ask("reset", scope="first")
        self.stop()
        self.start()
        for op in ("export", "export_context"):
            self.assertEqual(self.ask(op, scope="first"), "[]")
            self.assertTrue(json.loads(self.ask(op, scope="second")))
        self.assertEqual(self.ask(scope="second", context="topic"), "second")

    def test_compiler(self):
        for typ, entry in [("skk", "あ /亜/"), ("mozc", "あ\t1\t2\t1\t亜")]:
            dest = self.home / "dictionary.bin"
            self.cli(entry, "compile", typ, dest)
            self.assertEqual(self.cli("a \n", "ime"), "亜")
            dest.unlink()

    def test_personal_overlays_match_cli_skk_and_restarted_daemon(self):
        (self.home / "dictionary.skk").write_text("あ /亜/\n")
        (self.home / "dictionary.tsv").write_text("い\t0\t0\t1\t伊\n")
        (self.home / "registered.tsv").write_text("う\t0\t0\t1\t宇\n")
        for mapped in (False, True):
            self.stop()
            if mapped:
                self.cli("え /絵/", "compile", "skk", self.home / "dictionary.bin")
            self.start()
            for key, reading, expected in [("a","あ","亜"), ("i","い","伊"), ("u","う","宇")]:
                with self.subTest(mapped=mapped, reading=reading):
                    self.assertEqual(self.cli(key + " \n", "ime"), expected)
                    self.assertEqual(self.cli(key.upper() + " \n", "skk"), expected)
                    self.assertEqual(json.loads(self.ask("convert", value=reading))[0], expected)

    def test_matrix(self):
        dest = self.home / "dictionary.bin"
        matrix = self.home / "matrix"
        matrix.write_text("2\n0\n0\n0\n0\n")
        self.cli("あ\t1\t1\t1\t亜", "compile", "mozc", dest, matrix)
        self.assertEqual(self.cli("a \n", "ime"), "亜")
        self.assertEqual(dest.read_bytes()[:5], b"TSGD\x02")

    def test_matrix_ranking(self):
        dest = self.home / "dictionary.bin"
        entries = "あ\t0\t1\t1\tA\nあ\t0\t2\t2\tB\nい\t2\t0\t0\tY"
        self.cli(entries, "compile", "mozc", dest)
        self.assertEqual(self.cli("ai \n", "ime"), "AY")
        dest.unlink()
        matrix = self.home / "matrix"
        matrix.write_text("3\n0\n0\n0\n0\n0\n20\n0\n0\n0\n")
        self.cli(entries, "compile", "mozc", dest, matrix)
        self.assertEqual(self.cli("ai \n", "ime"), "BY")

    def test_state_link(self):
        self.stop()
        lock = self.home / "daemon.lock"
        lock.unlink()
        marker = self.home / "marker"
        marker.write_text("sentinel")
        lock.symlink_to(marker)
        status = subprocess.run([BIN / "tsugud", "--stdio"], env=self.env,
                                input=b"", stderr=subprocess.DEVNULL, timeout=3)
        self.assertNotEqual(status.returncode, 0)
        self.assertEqual(marker.read_text(), "sentinel")

    def test_model_lifecycle(self):
        self.assertEqual(self.ask("unload"), "")
        self.assertEqual(json.loads(self.ask("status")), {"completion": False, "conversion": False})
        self.assertEqual(self.ask("warm"), "")
        self.assertEqual(self.ask(), "")

    def test_kana_offer_fails_closed_and_honors_local_preference(self):
        def offer(op):
            return json.loads(self.ask(op, language="kana", value="にほん"))
        for op in ("offer", "offer_async"):
            self.assertIsNone(self.ask(op, language="rust", value="にほん"))
            self.assertIsNone(self.ask(op, language="kana", value=""))
            self.assertEqual(offer(op), [["日本", "二本", "にほん"], None])
        self.ask("learn", language="kana", prefix="にほん", value="二本")
        for op in ("offer", "offer_async"):
            self.assertEqual(offer(op), [["二本", "日本", "にほん"], None])
        self.assertEqual(self.ask("export", scope="other", language="kana"), "[]")

    def test_learned_kana_rechecks_the_full_ime_window(self):
        reading = "れっせん"
        words = [f"候補{i}" for i in range(1, 18)]

        def reload(entries):
            self.stop()
            (self.home / "dictionary.tsv").write_text("".join(
                f"{reading}\t0\t0\t{i}\t{word}\n" for i, word in enumerate(entries, 1)),
                encoding="utf-8")
            self.start()

        def check(expected, scope="editor"):
            for op in ("convert", "offer", "offer_async"):
                reply = json.loads(self.ask(op, language="kana", scope=scope, value=reading))
                self.assertEqual(reply, expected if op == "convert" else [expected, None], op)

        reload(words)
        check(words[:8])
        for rank in (8, 9, 16, 17):
            value = words[rank - 1]
            self.ask("learn", language="kana", prefix=reading, value=value)
            expected = [value] + words[:7] if rank <= 16 else words[:8]
            check(expected)
            check(words[:8], "other")
            if rank == 16:
                reload(words)
                check(expected)
                reload(words[:15])
                check(words[:8])
                reload(words)
                check(expected)
            self.ask("reset", language="kana")
            check(words[:8])

    def test_removed_winner_does_not_hide_other_learned_choices(self):
        reading = "れっせん"
        words = [f"候補{i}" for i in range(1, 17)]
        self.stop()
        (self.home / "dictionary.tsv").write_text("".join(
            f"{reading}\t0\t0\t{i}\t{word}\n" for i, word in enumerate(words[:15], 1)),
            encoding="utf-8")
        self.start()

        def top(context="", scope="editor"):
            return json.loads(self.ask("convert", language="kana", scope=scope,
                                       context=context, value=reading))[0]

        for rank, count, context in [(12, 4, ""), (5, 2, "meeting"), (16, 6, "meeting")]:
            for _ in range(count):
                self.ask("learn", language="kana", prefix=reading, value=words[rank - 1],
                         context=context)
        self.assertEqual(top(), words[11])
        self.assertEqual(top("meeting"), words[4])
        self.assertEqual(top("other"), words[11])
        self.assertEqual(top("meeting", scope="other"), words[0])
        self.assertEqual(self.ask("correct", language="kana", prefix=reading), words[15])
        self.ask("reset", language="kana")
        self.assertEqual(top("meeting"), words[0])

    def test_fallback(self):
        self.assertEqual(json.loads(self.ask("convert", value="にほんご"))[0], "日本語")
        self.assertEqual(self.ask(suffix="}"), "")

    def test_identifier_fallback_respects_selection_and_right_context(self):
        prefix = "use std::collections::HashMap;\nfn run() { let value = Hash"
        both = "use std::collections::HashSet;\n" + prefix
        suffix = "::new(); }"
        for op in ("preview", "complete"):
            with self.subTest(op=op):
                self.assertEqual(self.ask(op, prefix=prefix, suffix=suffix), "Map")
                self.assertEqual(self.ask(op, prefix=prefix, suffix="Map" + suffix), "")
                self.assertEqual(self.ask(op, prefix=both, suffix=suffix), "")
                self.assertEqual(self.ask(op, prefix=both, suffix="et" + suffix), "S")
                self.assertEqual(self.ask(op, language="python", prefix="task.rend", suffix="_state()",
                                          symbols="render_scene render_state"), "er")
                self.assertEqual(self.ask("export"), "[]")
                self.ask("learn", prefix=prefix, value="Set")
                self.assertEqual(self.ask(op, prefix=prefix, suffix=suffix), "Set")
                self.assertEqual(self.ask(op, scope="other", prefix=prefix, suffix=suffix), "Map")
                self.ask("reset")
                self.assertEqual(self.ask(op, prefix=prefix, suffix=suffix), "Map")

    def test_local_bindings_require_the_same_rust_function(self):
        source = "fn other() { let render_scene = 9; } fn run() { let render_state = 1; "
        for op in ("preview", "complete"):
            with self.subTest(op=op):
                self.assertEqual(self.ask(op, prefix=source + "consume(rend", suffix="_state); }"), "er")
                self.assertEqual(self.ask(op, prefix=source + "let result = rend", suffix="; }"), "er_state")
                self.assertEqual(self.ask(op, prefix=source + "task.rend", suffix="; }"), "")
                self.assertEqual(self.ask(op, prefix=source + "let render_scene = 2; rend", suffix=" }"), "")
                self.assertEqual(self.ask(op, prefix=source + "} fn next() { rend", suffix=" }"), "")

    def test_enum_fallback_uses_qualified_type(self):
        source = "enum State { Running, Waiting(u32) }\nenum Mode { Runner }\nfn run() { let s = "
        for op in ("preview", "complete"):
            with self.subTest(op=op):
                self.assertEqual(self.ask(op, prefix=source + "State::Runn", suffix="g; }"), "in")
                self.assertEqual(self.ask(op, prefix=source + "Mode::Runn", suffix="; }"), "er")
                self.assertEqual(self.ask(op, prefix=source + "State::Wait", suffix="(0); }"), "ing")
                self.assertEqual(self.ask(op, prefix=source + "Other::Runn"), "")
                self.assertEqual(self.ask(op, prefix=source + "Runn"), "")
                for extra in ("fn Runner() {}", "struct Runner;"):
                    prefix = extra + source + "State::Runn"
                    self.assertEqual(self.ask(op, prefix=prefix, symbols="Runner"), "ing")
                    self.assertEqual(self.ask(op, prefix=prefix.replace("Running,", "")), "")
                nested = "mod tasks { enum State { Runner } } " + source
                self.assertEqual(self.ask(op, prefix=nested + "State::Runn"), "ing")
                self.assertEqual(self.ask(op, prefix=nested + "tasks::State::Runn"), "er")

    def test_dense_context_continuation_survives_restart(self):
        for i in range(100):
            self.ask("learn", language="text", prefix="Thanks", value=f" for report {i:03}.",
                     context="work" if i == 49 else "other")
        self.stop()
        self.start()
        for op in ("preview", "complete"):
            for typed in ("Tha", "Thanks", "Thanks for", "Thanks for report 0"):
                text = self.ask(op, language="text", prefix="Done. " + typed,
                                context="work", suffix=". Next.")
                self.assertEqual(typed + text, "Thanks for report 049")
        self.ask("reset", language="text")
        self.assertEqual(self.ask("preview", language="text", prefix="Thanks for", context="work"), "")

    def test_repeated_prose_with_right_context(self):
        for line, key, next_sentence in [
            ("資料を送ります。", "資料を送", "次の連絡です。"),
            ("Please review the example.", "Please review", " Thank you."),
            ("確認中のPRです。", "確認中の", "次の連絡です。"),
        ]:
            for following in ["", next_sentence]:
                suffix = line[-1] + following
                reply = self.ask("preview", language="text", prefix=line + "\n" + key,
                                 suffix=suffix)
                self.assertEqual(key + reply + suffix, line + following)
        self.assertEqual(self.ask("export", language="text"), "[]")

    def test_right_context_alone_switches_the_full_and_partial_completion(self):
        source = "let counter = 42; // before\nlet counter = 73; // after\nlet coun"
        for typed in ("", "ter"):
            for op in ("preview", "complete"):
                for label, number in (("before", 42), ("after", 73), ("before", 42)):
                    prefix = source + typed
                    reply = self.ask(op, prefix=prefix, suffix=" // " + label)
                    self.assertEqual(prefix + reply, source + f"ter = {number};")

    def test_repeated_line(self):
        self.assertEqual(self.ask(prefix="println!(x);\n  print", suffix=");"), "ln!(x")
        self.assertEqual(self.ask(prefix="println!(x);\n  print", suffix="; }"), "")

    def test_conversion_memory(self):
        self.ask("learn", language="kana", prefix="にほん", value="二本")
        self.assertEqual(json.loads(self.ask("convert", language="kana", value="にほん"))[0], "二本")
        self.assertEqual(json.loads(self.ask("convert", language="text", value="にほん"))[0], "日本")
        self.assertIsNone(self.ask("convert", value="あ"*400))

    def test_context_and_prefix(self):
        self.ask("learn", language="text", prefix="Thanks", value=" for reviewing.")
        self.assertEqual(self.ask(language="text", prefix="Tha", suffix="."), "nks for reviewing")
        self.assertEqual(self.ask(language="text", prefix="Tha", scope="elsewhere"), "")
        self.ask("learn", language="text", prefix="Thanks", context="meeting", value=" for joining.")
        self.assertEqual(self.ask(language="text", prefix="Thanks", context="meeting"), " for joining.")
        self.ask("reset", language="text")
        self.assertEqual(self.ask("export_context", language="text"), "[]")

    def test_typo(self):
        self.ask("learn", language="kana", prefix="nihongo", value="日本語")
        for typo in ["nihogno", "nihong", "nihonngo", "nihongu"]:
            self.assertEqual(self.ask("correct", language="kana", prefix=typo), "日本語")
            self.assertEqual(self.ask("correct", language="text", prefix=typo), "")

    def test_privacy(self):
        self.ask("learn", value="secret")
        self.assertEqual(self.ask(scope="browser"), "")
        self.assertEqual(self.ask(language="go"), "")
        self.assertEqual(self.ask(scope=""), None)
        self.assertEqual(self.ask("reset", scope="browser"), "")
        self.assertEqual(self.ask(), "secret")
        self.ask("reset")
        self.assertEqual(self.ask(), "")

    @unittest.skipIf(STDIO, "socket isolation")
    def test_cli_rejects_saturated_listener_and_recovers(self):
        req = json.dumps(dict(op="status", scope="fixture", language="text"))
        with tempfile.TemporaryDirectory() as home, socket.socket(socket.AF_UNIX) as server:
            path = str(Path(home) / "tsugu.sock")
            server.bind(path)
            server.listen(1)
            # Leave all pending connections unaccepted. Darwin may refuse a
            # full queue, Linux may park a blocking connect indefinitely.
            for _ in range(32):
                pending = socket.socket(socket.AF_UNIX)
                self.addCleanup(pending.close)
                pending.settimeout(.1)
                try:
                    pending.connect(path)
                except (BlockingIOError, ConnectionRefusedError, TimeoutError):
                    break
            else:
                self.fail("could not fill listener queue")
            blocked = subprocess.run([BIN / "tsugu", "rpc"], input=req.encode(),
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                     env=dict(self.env, TSUGU_HOME=home), timeout=2)
            self.assertNotEqual(blocked.returncode, 0)
            self.assertEqual(blocked.stdout, b"")
        self.assertIn("completion", json.loads(self.cli(req, "rpc")))

    def test_recovery(self):
        self.ask("learn", prefix="一", value="二\n三")
        self.stop()
        self.start()
        self.assertEqual(self.ask(prefix="一"), "二\n三")
        self.assertEqual(json.loads(self.ask("export")), [["一", "二\n三", 1]])

    def test_frequency(self):
        for word in ["A", "B", "B"]:
            self.ask("learn", value=word)
        self.assertEqual(self.ask("correct"), "B")
        self.assertEqual(self.ask(prefix="another probe"), "B")

    @unittest.skipIf(STDIO, "socket request framing")
    def test_incomplete_learn_expires_and_next_frame_recovers(self):
        request = dict(op="learn", scope="editor", language="rust",
                       prefix="probe", value="未確定")
        data = json.dumps(request, ensure_ascii=False).encode()
        # A syntactically complete request still needs its line terminator.
        # Neither EOF nor progress on an incomplete frame authorizes learning.
        for eof in (True, False):
            with self.subTest(eof=eof), socket.socket(socket.AF_UNIX) as peer:
                peer.settimeout(5)
                peer.connect(self.path)
                peer.sendall(data)
                if eof:
                    peer.shutdown(socket.SHUT_WR)
                else:
                    # Keep making progress within each individual read timeout.
                    # The 2 s absolute request budget must still close the peer.
                    deadline = time.monotonic() + 6
                    while not select.select([peer], [], [], .25)[0]:
                        self.assertLess(time.monotonic(), deadline, "request deadline was extended")
                        try:
                            peer.sendall(b" ")
                        except (BrokenPipeError, ConnectionResetError):
                            break
                try:
                    self.assertEqual(peer.recv(1), b"")
                except ConnectionResetError:
                    pass
                self.assertIsNone(self.proc.poll())
                self.assertEqual(self.ask("export"), "[]")

        # Split the first UTF-8 scalar at the reader's 4096-byte boundary.
        # One new, correctly terminated frame must learn exactly once.
        padding = 4095 - data.index("未".encode())
        self.assertEqual(self.raw(b" " * padding + data + b"\n"), b'""\n')
        self.assertEqual(self.ask(), "未確定")
        self.assertEqual(json.loads(self.ask("export")), [["probe", "未確定", 1]])

    @unittest.skipIf(STDIO, "socket isolation")
    def test_bad_frames(self):
        for frame in [b"{\n", b"\xff\n", b"x"*65536]:
            try:
                self.assertFalse(self.raw(frame))
            except ConnectionResetError:
                pass
        self.assertIsNone(self.ask("unknown"))
        self.assertIsNone(self.ask(prefix="a"*33000))
        self.assertEqual(self.ask(), "")

    def test_exclusive(self):
        self.assertNotEqual(subprocess.run([BIN / "tsugud"], env=self.env,
                            stderr=subprocess.DEVNULL, timeout=3).returncode, 0)
        self.assertEqual(self.ask(), "")

    @unittest.skipIf(STDIO, "concurrent sockets")
    def test_parallel(self):
        def run(i):
            key = str(i)
            self.ask("learn", scope=key, value=key)
            return self.ask(scope=key)
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            self.assertEqual(list(pool.map(run, range(100))), list(map(str, range(100))))

    def test_warm(self):
        self.ask("learn", value="sample")
        samples = []
        for _ in range(1000):
            start = time.perf_counter_ns()
            self.assertEqual(self.ask(), "sample")
            samples.append((time.perf_counter_ns() - start) / 1000)
        p = statistics.quantiles(samples, n=100)
        print(f"Warm {'stdio' if STDIO else 'UDS'} history lookup in microseconds, p50={p[49]:.1f} p95={p[94]:.1f} p99={p[98]:.1f}")


if __name__ == "__main__":
    unittest.main()
