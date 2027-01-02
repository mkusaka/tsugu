"""Offline history regression and latency probe. Run from the workspace root.

    cargo +ohm build --locked --release -p tsugu-completion --bin tsugud
    python3 tests/history_perf.py

Pass --daemon PATH --samples 3 for an older binary. All writes are inside a
fresh disposable profile. Synthetic text and alternatives share one app and
language to expose scans. The 1,001-way context tie is a stress case.
Python SQLite reports illustrative plans. The daemon uses bundled SQLite.
Stdio timings include serialization. Model and UI costs are excluded.
"""
import argparse
import json
import math
import os
from pathlib import Path
import select
import sqlite3
import subprocess
import tempfile
import time


def seed(db):
    # Simulate a populated profile from before the context index was added.
    db.executescript("""
        DROP INDEX IF EXISTS context_preferred;
        DROP INDEX IF EXISTS repeated_text;
        BEGIN;
        WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<98999)
        INSERT INTO memory
          SELECT 'fixture','text',printf('job%05d',i),printf('value-%05d',i),
                 CASE WHEN i=12345 THEN 20 WHEN i=90000 THEN 2 ELSE 1 END FROM n;
        WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<999)
        INSERT INTO memory
          SELECT 'fixture','text','job90000',printf('alternative-%03d',i),1 FROM n;
        INSERT INTO associations
          SELECT scope,lang,'work',key,value,1 FROM memory;
        WITH positions(i) AS (VALUES(0),(1),(2),(3),(4),(5),(6),(7),(8))
        INSERT OR IGNORE INTO spelling
          SELECT scope,lang,
                 CASE WHEN i=0 THEN key ELSE substr(key,1,i-1)||substr(key,i+1) END,key
          FROM memory CROSS JOIN positions;
        COMMIT;
    """)
    for table in ("memory", "associations", "spelling"):
        count, = db.execute(f"SELECT count(*) FROM {table}").fetchone()
        print(table, count, flush=True)


def plans(db):
    print(f"Python SQLite {sqlite3.sqlite_version}")
    # Retain the historical join comparison alongside the current probes.
    for join in ("JOIN", "CROSS JOIN"):
        sql = f"""SELECT m.hits,m.key,m.value FROM spelling AS s
                  {join} memory AS m USING(scope,lang,key)
                  WHERE s.scope=? AND s.lang=? AND s.signature=?
                  ORDER BY m.hits DESC,m.key,m.value LIMIT 32"""
        args = ("fixture", "text", "job1245")
        print(join, [r[3] for r in db.execute("EXPLAIN QUERY PLAN " + sql, args)])
        result = db.execute(sql, args).fetchall()
        if join == "JOIN":
            reference = result
        elif result != reference:
            raise AssertionError("signature lookup changed ranking")
    for label, sql in (
        ("spelling", """SELECT key FROM spelling
                        WHERE scope=? AND lang=? AND signature=? ORDER BY key"""),
        ("preferred", """SELECT value,hits FROM memory
                         WHERE scope=? AND lang=? AND key=?
                         ORDER BY hits DESC,value LIMIT 1"""),
    ):
        args = ("fixture", "text", "job1245" if label == "spelling" else "job12345")
        print(label, [r[3] for r in db.execute("EXPLAIN QUERY PLAN " + sql, args)])
    sql = """SELECT value FROM associations WHERE scope=? AND lang=? AND context=? AND key=?
             ORDER BY hits DESC,value LIMIT 1"""
    args = ("fixture", "text", "work", "job90000")
    print("context", [r[3] for r in db.execute("EXPLAIN QUERY PLAN " + sql, args)])


def probe(child, count):
    def call(op, scope="fixture", **fields):
        payload = dict(scope=scope, language="text", op=op, **fields)
        child.stdin.write(json.dumps(payload).encode() + b"\n")
        child.stdin.flush()
        if not select.select([child.stdout], [], [], 15)[0]:
            raise TimeoutError(f"{op} timed out")
        return json.loads(child.stdout.readline())

    started = time.perf_counter_ns()
    call("status")
    print(f"profile startup through status {(time.perf_counter_ns()-started)/1e6:.3f} ms")
    # A single-use phrase separated from its continuation by all 99,000
    # numbered keys. It cannot be recovered via the repeated-text index.
    call("learn", prefix="job", value="work started")
    # The lexical window for "job" omits 049, and all numbered keys
    # separate "job" from "jobstatus" in both global and work history.
    for i in range(64):
        call("learn", prefix="job", value=f"status-{i:03}", context="work" if i == 49 else "other")
    middle = "Please take some time to review job23450"
    cases = [
        ("learn", "learn", dict(prefix="にほん", value="二本", context="work"), ""),
        ("exact", "complete", dict(prefix="job90000"), "value-90000"),
        ("context", "complete", dict(prefix="job90000", context="work"), "alternative-000"),
        ("partial", "complete", dict(prefix="job2345"), "0value-23450"),
        ("broad-prefix", "preview", dict(prefix="job1"), "2345value-12345"),
        ("resume", "preview", dict(prefix="job23450val", suffix="50."), "ue-234"),
        ("resume-miss", "preview", dict(prefix="job23450other"), ""),
        ("buried", "preview", dict(prefix="jobwo"), "rk started"),
        ("buried-context", "preview", dict(prefix="jobstatus-", context="work"), "049"),
        ("buried-default", "preview", dict(prefix="jobstatus-"), "000"),
        ("dense-resume", "preview", dict(prefix="job90000alternative-5", context="work"), "00"),
        ("mid-word", "preview", dict(prefix=middle + "val", suffix="50."), "ue-234"),
        ("mid-miss", "preview", dict(prefix=middle + "other"), ""),
        ("fresh-scope", "preview", dict(scope="new-document", prefix=middle + "val"), ""),
        ("fresh-correction", "correct", dict(scope="new-document",
                                             prefix="abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL"), ""),
        ("dictionary", "convert", dict(value="にほん"), "二本"),
        ("typo", "correct", dict(prefix="job12x45"), "value-12345"),
        ("context-typo", "correct", dict(prefix="job9x000", context="work"), "alternative-000"),
        ("miss", "correct", dict(prefix="unknown"), ""),
        ("overlapping-context", "preview", dict(prefix="jobstatus-", context="work"), "049"),
        ("overlapping-default", "preview", dict(prefix="jobstatus-"), "alt000"),
    ]
    for name, op, fields, expected in cases:
        if name == "overlapping-context":
            # Fill the global window with another context's longer key.
            # Only work should keep the shorter context-specific choice.
            for i in range(40):
                call("learn", prefix="jobs", value=f"tatus-alt{i:03}", context="other")
        samples = []
        for _ in range(count + 1):
            start = time.perf_counter_ns()
            result = call(op, **fields)
            samples.append((time.perf_counter_ns() - start) / 1e6)
            if op == "convert":
                result = json.loads(result)[0]
            if result != expected:
                raise AssertionError(f"unexpected {name} result")
        samples = sorted(samples[1:])
        print(f"{name} n={count} p50={samples[math.ceil(count*.50)-1]:.3f} "
              f"p95={samples[math.ceil(count*.95)-1]:.3f} ms", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    parser.add_argument("--daemon", type=Path, default=target / "release" / "tsugud")
    parser.add_argument("--samples", type=int, default=100)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSUGU_")}
        env["TSUGU_HOME"] = home
        command = [args.daemon, "--stdio"]
        subprocess.run(command, input=b"", env=env, check=True, timeout=10)
        path = Path(home) / "history.db"
        db = sqlite3.connect(path)
        try:
            seed(db)
            print(f"legacy database {path.stat().st_size} bytes")
        finally:
            db.close()
        with subprocess.Popen(command, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as child:
            try:
                probe(child, args.samples)
            finally:
                child.terminate()
        db = sqlite3.connect(path)
        try:
            print(f"opened database {path.stat().st_size} bytes")
            plans(db)
        finally:
            db.close()


if __name__ == "__main__":
    main()
