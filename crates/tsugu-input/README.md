# Tsugu input core

The core has no OS input callbacks or network clients. Dictionary loading reads a local file into a private anonymous mapping. Create one
`Session` per client. Send a key, apply the returned commit once, then replace
the marked text with the preedit. A false `handled` means the host should
process the key. The cursor is measured in UTF-16 units. Switching engine or
mode flushes pending input. The host must invalidate outstanding suggestions
when a document, focus, selection or composition changes.

## Editing model

The composer retains raw UTF-8 plus a byte cursor. It derives roman input
spans from `src/romaji.txt` and handles doubled consonants and ambiguous
syllabic n separately. SKK direct entry waits for ambiguous prefixes such
as `tc` in `matcha` or overlapping custom rules before emitting text.
The default rules include loanword combinations such as `who` (うぉ),
`twu` (とぅ) and `dwu` (どぅ). Use `xwa`, `xka` and `xke` for ゎ, ゕ and ゖ (ヮ, ヵ and ヶ
in katakana mode). Standard mode also accepts `lwa`, `lka` and `lke`.
SKK reserves initial `l` for ASCII mode.
Movement and deletion operate on completed input units
and pending ASCII keys. Movement, deletion and segment resizing
preserve extended grapheme clusters, including combining kana marks, flags,
skin tones and joined emoji. Completed romanization units remain atomic.

Standard mode preserves extensionless paths with an explicit relative
prefix (`./build`, `../src/lib`), multicomponent absolute paths such as
`/usr/local/bin/`, and URLs such as `http://localhost:8080/api`. A path
or URL can be committed as one segment. A final sentence period still
uses the active punctuation rule. An ordinary `ka/ki` remains か・き.

- Standard conversion begins with Space. Tab searches reading prefixes.
  Tab counts distinct surfaces toward the prediction limit, retaining the
  first occurrence in reading and cost order. A replay of the first two
  characters of each of the [256 public readings](../../docs/references.md)
  found duplicates in 226 of 256 lists of 16. With the same matrix, distinct
  choices summed across those lists rose from 3,136 to 4,096. Exact lookup
  still retains part-of-speech alternatives for conversion.
  If the entire prefix has no matches, Tab can complete the last word
  after a separately converted particle. For example, にほんのとうきょ
  can offer 日本の東京. The fallback accepts two or more trailing kana
  and inputs up to 512 bytes. It checks one dictionary row per possible
  next kana, ordering up to two surfaces per row by word and entry cost.
  It does not change direct prefix results or Space conversion.
  Space and Down cycle forward. Up cycles backward. Enter commits.
  Escape returns to the original composition, then cancels it.
  During candidate selection in either engine, Backspace and forward Delete
  first return to the reading. A second press edits at the visible caret.
  When reconverting a kanji selection, an exact dictionary match for the
  recovered reading remains selectable within the first 16 choices even
  when its ordinary conversion rank is lower. The first choice stays the same.
- Left and Right in conversion follow the selected dictionary path.
  Resize with Shrink or Extend and commit through the focus with
  CommitSegment. A move or resize that cannot change the focus or boundary
  preserves the selected candidates. Resizing also retains spellings for
  trailing segments whose readings and boundaries stay unchanged. The
  remaining reading stays editable. Frontends choose physical key bindings.
- SKK uses uppercase to start a reading, uppercase at its end to mark okuri,
  and Space for exact lookup. Type `KaKu` for 書く, then Space for 描く.
  If an okuri lookup misses, the active romanization table can supply
  another spelling of the same suffix. For example, `MaChi` can reuse
  待ち registered with `MaTi`. A new registration keeps the typed initial.
  Before lookup, Left and Right move within the reading and Delete removes
  the next unit. Inside a reading, shifted letters edit the reading at the
  caret. In both reading and registration, inserting roman keys before
  a completed kana unit leaves that unit intact. An unknown reading or another Space after the last candidate opens
  registration. Left, Right, Backspace and Delete edit the surface without
  changing the lookup key. Enter saves it and Escape returns to reading.
  A host can consume the registration once via `take_registration`, or
  via `take_registration_with_okuri` to retain the resolved suffix.
  SKK remembers the most recent stem for each matching ending. For example,
  registering 描く and then 書き under かk leaves 描 first for く and 書 first
  for き. Other endings use ordinary lookup. This adds no full-word
  preference to standard conversion.
  A four-field `#okuri-v1` header stores the key, suffix and stem immediately
  before the matching five-field registration. Older readers skip the header
  and still load the stem. A missing or mismatched next row discards the
  condition. Preserve `registered.tsv` when moving these preferences.
  The newest explicit registration wins zero-cost ties both immediately
  and when replaying `registered.tsv`. For equally ranked readings of the
  same surface, reconversion prefers the latest explicit full reading
  and skips abbreviated okuri keys. The writer skips an immediately
  repeated row and starts a new line after an interrupted append.
  Replay checks each registration independently. An invalid UTF-8 row,
  extra fields or control characters no longer hide other registrations.
  SKK displays a surface once even
  when the standard lattice retains multiple part-of-speech entries.
  Use `q` for katakana, `l` for ASCII and `/` to start a numeric reading.
  In direct mode, Space flushes pending keys and the space together.
  With no pending input it passes through to the host.
  Exact matches precede numeric templates. Both honor matching okuri groups.
  Each run of ASCII digits matches
  a `#` in the headword. Substitutions consume runs in order. Supported
  formats are ASCII (`#0`), full-width (`#1`), kanji digits (`#2`),
  positional kanji (`#3`), one exact first-word lookup (`#4`), formal kanji
  (`#5`), comma grouping (`#8`) and two-digit shogi notation (`#9`).
  Positional formats support 20 significant digits. Invalid templates
  are skipped. Bare numbers also get full-width and kanji-digit fallbacks.
  Registration currently accepts literal and kana input without recursive
  nested conversion. Full DDSKK commands and Lisp evaluation are excluded.
- `reorder_candidates` only moves existing standard candidates. Asynchronous
  callers must guard it with their own session and revision checks.

## Dictionary and scoring

The tiny bundled lexicon is synthetic. Import UTF-8 SKK-JISYO or Mozc-style
tab-separated reading, left ID, right ID, integer cost and surface fields.
`import_skk` and `export_skk` retain annotations and conditional okuri groups.
A matching suffix promotes its group before the unconditional candidates.
Text export writes each registered suffix preference ahead of the imported
groups. A fresh import retains the first choice for 描く and 書き even when
both use the same headword. Keep the registration log for chronological
history and reverse-lookup preferences.
Importing the same overlay again keeps a single copy of each identical
okuri group. SKK text lists a surface once per headword even when multiple
ordinary entries have different part-of-speech IDs.
Annotations never enter committed text. A restricted single-string
`(concat "...")` notation quotes slashes, semicolons and reserved leading
characters. Parsing does not evaluate Lisp. Arbitrary expressions are skipped.
Text export normalizes ordering and quoting, omits comments and excludes
headwords with whitespace or a leading semicolon. The TSGD binary stores
ordinary words, costs and connection edges. It omits SKK annotations and
conditional groups. Use the UTF-8 overlay for these features and compare
the binary against `export_skk_surfaces`.

An isolated replay used [SKK-JISYO.L](https://github.com/skk-dev/dict/blob/master/SKK-JISYO.L)
blob `87f846bd57174ed0968475c7015c520abf32558f`. Select entry lines with
`(concat `, the first 150 annotated entries, and headwords containing `#`.
Deduplicate lines and transcode EUC-JP to UTF-8. Import, compact, export,
reimport and export again. All 725 reading lines and 2,310 imported
candidates survived. The two exports matched, with 410 annotation separators.
Six quoted surfaces decoded to slash-containing values. Four other quoted
fields were annotations. No dictionary data is redistributed. This checks
text interchange, with synthetic tests covering numeric conversions and
conditional groups separately. See [DDSKK numeric conversion](https://ddskk.readthedocs.io/ja/latest/06_apps.html)
and the [upstream quoting table](https://github.com/skk-dev/ddskk/blob/master/skk-vars.el).

The binary format starts with `TSGD`. Version byte 1 goes directly to
records. Version byte 2 adds a little-endian u16 square dimension followed
by a row-major array of signed little-endian i32 connection costs and then
the same records. Both versions have records with an
8-bit tag. Edge (1) and word (2) records contain two little-endian u16 IDs
and a little-endian i32 cost. A word also carries reading and surface as
UTF-8 strings prefixed by little-endian u16 byte counts. Tag 0 ends the file.

Build with an ordered map, then call `compact` before sharing a dictionary.
The eager binary reader already does this. The compact index stores a sorted base
plus a mutable overlay. A registration clones only the overlay and affected
reading. Both prediction and serialization merge ordered ranges. For a compiled dictionary, use
`Dictionary::open`. It reads a private anonymous mmap snapshot, makes it
read-only, validates record boundaries, sort order, costs and UTF-8, then
resolves words lazily by reading. Changes to the source file cannot
invalidate a live mapping. This costs one full read and does not provide
shared file-backed demand paging. The loader caps file size at 512 MiB.
Only load trusted local dictionaries. Index and decoding allocations depend
on the number of entries, and visiting every row populates all lazy caches.
FST comparison and Apple Silicon profiling remain open.

For mapped lexicons of at least 1 MiB, 7,571 row offsets (30,284 bytes)
narrow binary search using the first two hiragana. Missing kana and other
characters keep their lexicographic insertion points. The on-disk format
and personal overlay are unchanged.

A Linux process linked both optimized Ohm builds and alternated them
on 440 warmed inputs (60 references, 256 published observations, 76
fallback cases and 48 clause fixtures). Top-16 conversion and top-8
prediction agreed for every input. The table gives medians across 24
pairs of batch means. Each batch repeated the inputs 15 times for exact
lookup, four times for prefix enumeration, and once for conversion.

| Per input | Full search | Narrowed search | Faster pairs |
| --- | ---: | ---: | ---: |
| Exact lookup | 426 ns | 141 ns | 24/24 |
| Enumerate matching prefixes | 2,033 ns | 900 ns | 24/24 |
| Top-16 conversion | 352.6 µs | 340.7 µs | 16/24 |

The tradeoff is additional work during opening. Median open time in
12 alternating pairs rose from 150.2 to 157.7 ms. Separate processes on
the shared host had highly variable open and conversion times.

An additional shortcut uses the first row of a group as the insertion
point for one or two hiragana without trailing characters. With the
first one and two characters of the same inputs (880 probes, duplicates
retained), median batch means across 24 alternating pairs went from
54 to 17.5 ns for exact lookup and 70.5 to 29.5 ns for prefix enumeration.
The improvement was specific to short keys. Whole-sentence results
varied from run to run. Ordered top-16 conversions and top-8 predictions
matched for the original inputs and all short probes.

Lattice nodes keep the cheapest paths for each right ID. Each edge adds
the previous right to current left transition cost and the word cost.
ID zero handles sentence ends. Missing transitions cost zero. An unknown
grapheme is always reachable at cost 20,000. Output strings are deduplicated
after bounded search, so equivalent paths can yield fewer candidates than
requested. Search is capped at 64 paths per context and text over 4,096
bytes passes through. Lexical units approximate phrase boundaries until
a language-specific phrase model is available.

Conversion reuses one buffer for tracing candidates and sizes each output
from its segments. Panels of up to 16 candidates compare displayed strings
directly. Larger requests retain hashed membership. On the 42 public
readings in `tests/dictionary_allocations.py`, the 16-candidate Linux
release replay reduced allocations from 25,507 to 23,163, resizes from
6,292 to 3,399 and requested bytes from 8,613,610 to 8,280,712. Three
warmed passes agreed. Separate wall-clock trials varied with CPU load.
A differential check of 209 readings at ten candidate limits produced
identical ordered lists before and after the change.

## Reproduction

Run these commands from this crate with the local Ohm toolchain.

```sh
cargo +ohm test --tests --example compare
cargo +ohm bench --bench input
cargo +ohm run --example compare
cargo +ohm run --example compare -- tests/golden.tsv private/reference.tsv
```

The runner accepts UTF-8 TSV rows of ID, engine, input, and expected output.
Standard inputs receive Space and flush. SKK inputs use underscore for
Space. Provide offline outputs from a reference IME as ID and output
pairs in a second TSV. An optional third argument loads a compiled Tsugu
dictionary. The runner rejects missing or duplicate IDs and reports only
aggregate accuracy and agreement. Use synthetic inputs in CI. The included
12 examples passed against the bundled dictionary. No independent upstream
accuracy measurement is implied.

The deterministic stress test runs 50,000 input events. An independent
plain-text editing model also checks the preedit and UTF-16 cursor after
each insertion, movement or deletion. Both sides use the same Unicode
grapheme segmenter. The comparison tests editing behavior, not Unicode
conformance. Normal runs check 4 seeds of 250 edits. To run 100 seeds
of 10,000 edits, run the following from the workspace root.

```sh
TSUGU_LONG_UNICODE_TEST=1 cargo +ohm test --release --locked -p tsugu-input \
  --test graphemes unicode_edits_match_a_plain_text_buffer -- --exact
```

The million-edit Linux release replay passed on all 100 seeds.
The failure message includes the initial seed and zero-based edit number.
The separate `verification` workspace contains a bounded UTF-16 round-trip proof harness.
Run `cargo kani` there and record results separately.

### Coverage-guided fuzzing

Both targets completed 15,000 libFuzzer executions each on Linux x86-64
with AddressSanitizer and no reported address errors or failed assertions.
Earlier attempts reached 25,000 units per target but LeakSanitizer failed at
shutdown because the sandbox restricted process inspection. The clean runs
used fresh corpora with leak detection disabled. Leak safety remains untested.

| Target | Seed files | Inline 8-bit counters | Final libFuzzer cov | Features |
| --- | ---: | ---: | ---: | ---: |
| events | 7 | 22,077 | 2,613 | 12,276 |
| dictionary | 8 | 22,572 | 859 | 1,960 |

The event target decodes up to 2,048 bytes as lossy UTF-8, preserving
Unicode clusters across neighboring malformed bytes. It processes at most
512 events and checks cursor and selection bounds. The dictionary target
round-trips binary, SKK and Mozc inputs. Coverage counts describe these
instrumented binaries and cannot establish exhaustive Unicode coverage.

The separate `edits` target compares cached rankings with fresh conversion
after each NUL-separated snapshot, last-character deletion, restoration and
dictionary insertion. Run it from this crate with cargo-fuzz installed.

```bash
cargo +nightly fuzz run edits -- -max_len=1024 -runs=25000
```

Run from this crate in Bash. Ohm 1.100.0-18 supplied LLVM 23 instrumentation.
This installation lacked the ASan archive, so the linker used the LLVM 23
runtime shipped with Rust stable 1.101.0. Use matching LLVM runtimes.

```bash
cd fuzz
export CARGO_TARGET_DIR="$(mktemp -d)"
asan="$(rustc +stable --print target-libdir)/librustc-stable_rt.asan.a"
export RUSTFLAGS="-C link-arg=-fuse-ld=mold -Zsanitizer=address -Zexternal-clangrt \
-C link-arg=-Wl,--whole-archive -C link-arg=$asan -C link-arg=-Wl,--no-whole-archive \
-C passes=sancov-module -C llvm-args=-sanitizer-coverage-level=3 \
-C llvm-args=-sanitizer-coverage-inline-8bit-counters \
-C llvm-args=-sanitizer-coverage-pc-table \
-C llvm-args=-sanitizer-coverage-trace-compares -C force-frame-pointers=yes"
cargo +ohm build --release --locked --target x86_64-unknown-linux-gnu --bins -j 3
cd "$CARGO_TARGET_DIR"
python3 - <<'PYTHON'
from pathlib import Path
import os
root = Path(os.environ["CARGO_TARGET_DIR"])
for target in ["events", "dictionary"]:
    (root / target).mkdir(parents=True, exist_ok=True)
for i, g in enumerate(["👩🏽‍💻", "🇯🇵", "か\u3099", "1️⃣", "\u0600\u0600a", "✈️"]):
    (root / "events" / str(i)).write_bytes(f"前{g}後\x07\x05{g} \x0e\x0c\n".encode())
    (root / "dictionary" / str(i)).write_bytes(f"かな /{g}/仮名/\n{g}\t0\t0\t1\t字\n".encode())
(root / "events" / "modes").write_bytes(b"nihogno \n\x00KaKu \n\x01nihongo \n")
(root / "dictionary" / "v1").write_bytes(b"TSGD\x01")
(root / "dictionary" / "v2").write_bytes(b"TSGD\x02\x01\0\0\0\0\0")
PYTHON
export ASAN_OPTIONS=detect_leaks=0
for name in dictionary events
do
  "x86_64-unknown-linux-gnu/release/$name" "$name" -seed=20261230 \
    -runs=15000 -max_len=2048 -timeout=10 -print_final_stats=1 || exit 1
done
```

## Measurements

The benchmark warms up with 1,000 operations, then reports 10,000 timed
samples on a shared Linux x86-64 AMD EPYC host. It adds 200,000 synthetic
readings to the bundled sample and requests 16 conversion alternatives
for にほんごにゅうりょくのてすと. Timings include result destruction.
Two additional timings report whole operations on the compact index.
`grapheme_replace_5_keys` deletes a single emoji between two kanji and
retypes its four scalars. `ime_skk_cycle_17_keys` converts `nihongo`,
switches to SKK, cycles the `KaKu` candidate and switches back after
committing. The harness checks the resulting text outside the timed loops.
The per-key `handle` timing uses a continuous loop of
`nihongonyuuryokunotesuto`, Space, Enter across warm-up and measurement.
It includes conversion and commit events.
These numbers cannot establish Apple Silicon latency, power or memory.

On a shared AMD EPYC 9V74 with Ohm 1.100.0-18 and mold,
`cargo +ohm bench -p tsugu-input --bench input --locked` measured
the following warm latencies in microseconds on the compact index.

| Operation | p50 (µs) | p95 (µs) | p99 (µs) |
| --- | ---: | ---: | ---: |
| One event in the continuous trace | 1.713 | 5.448 | 66.561 |
| Grapheme replacement, all five events | 4.657 | 5.428 | 6.119 |
| Standard and SKK cycle, all 17 events | 17.266 | 18.898 | 50.346 |
| Romanization | 2.504 | 2.795 | 3.024 |
| Single-edit correction before indexing | 183.757 | 322.517 | 1968.480 |
| Single-edit correction after indexing | 15.373 | 32.339 | 106.711 |
| Dictionary conversion | 60.421 | 172.320 | 1152.942 |

The ordinary input trace has no typo. The second correction row comes
from a separate run of the same benchmark on the same machine after the
rule lookup change. Three more runs of that optimized binary measured
correction p99 of 132.590, 63.636 and 151.188 µs. Shared CPU load varies.
These timings exclude cold index construction and platform display overhead.
The correction test measures the suggestion pass alone on `nihogno`.

Earlier measurements comparing storage layouts follow.

| Operation | Ordered map | Compact index |
| --- | ---: | ---: |
| Exact p95 | 1.812 µs | 4.266 µs |
| Prefix prediction p95 | 1.302 µs | 1.232 µs |
| Conversion p95 | 44.157 µs | 59.870 µs |
| First write to a clone, one observation | 62.278 ms | 0.070 ms |

Compaction took 99.6 ms once. The extra cost of binary search was small
in absolute terms, while splitting off the overlay avoided copying the
entire dictionary during registration. Prefer compaction at load time.
A separate run before and after bounding roman lookups by the longest
rule and borrowing spans measured median romanization at 7.031 µs and
1.362 µs respectively. Compiler and load differed between those runs,
so the precise speedup needs replication under controlled conditions.

### Startup with a real lexicon

Seven fresh Linux processes per reader, alternating, release Ohm build,
warm filesystem cache on shared x86-64 hardware. The input came from
[Janome 0.5.0](https://pypi.org/project/Janome/0.5.0/), whose NOTICE identifies
MeCab IPADIC 2.7.0-20070801. The [exporter](../../docs/comparisons/ipadic.py)
transliterated the readings, retaining word costs and IDs. There were 392,127
input rows and 14,946,942 compiled bytes. No connection matrix was imported.
This tests dictionary loading, not conversion accuracy. No IPADIC data
is redistributed. Keep derivatives local and review the original notices.

| Reader | Median load | Median resident KiB | Median peak KiB |
| --- | ---: | ---: | ---: |
| Eager buffered decode | 715.084 ms | 79,672 | 89,068 |
| Read-only snapshot | 71.739 ms | 22,244 | 22,244 |

Measure resident and peak memory after requesting 16 alternatives for
にほんごにゅうりょく once. Observed load times varied from 496 to 1,130 ms
for eager decode and 36 to 254 ms for snapshots. Treat them as directional
under shared host load. Repeat on a target Mac with cold storage.

Reproduce from the repository root in an isolated Python environment.
The compiler creates a fresh file, so choose an unused destination.

```sh
python3 -m pip install Janome==0.5.0
mkdir -p private
python3 docs/comparisons/ipadic.py | cargo +ohm run --release --bin tsugu -- compile mozc private/ipa.bin
cargo +ohm build --release -p tsugu-input --example startup
for i in 1 2 3 4 5 6 7; do
  for mode in eager mapped; do
    target/release/examples/startup "$mode" private/ipa.bin
  done
done
```

### Incremental conversion

`ConversionCache` retains the active session's path rows for readings up to
512 UTF-8 bytes. Edits preserve the shared grapheme prefix and recompute edges
crossing the edit. A changed dictionary identity or candidate budget
invalidates the lattice. Commit and session reset release cached text.
Longer readings use the same algorithm with transient rows. The iterative
path destructor avoids recursive release on a small input thread stack.

Technical tokens containing uppercase letters, underscores, namespace
separators, hashes or dotted alphabetic components can stay literal. This
heuristic favors preserving case-sensitive code. A Latin run containing
both ordinary romaji and a capitalized word without a separator can stay
literal as a whole. Use a composition boundary when that ambiguity matters.

Run `cargo +ohm bench --features bench --bench conversion` for Criterion estimates of exact
lookup, romanization, top-16 conversion and sequential prefixes of one
synthetic sentence with and without retained path rows. The benchmark
uses the bundled sample lexicon and includes constructing the cache.

A quick Criterion run under shared CPU load estimated 525 µs per complete
sequence of fresh prefixes and 229 µs when retaining the lattice. Confirm
with normal sample counts before relying on the ratio.

### Sentence choices and partial commits

The [48 synthetic sentences](tests/clauses.tsv) specify 91 places where
a writer might want to commit a prefix. They were fixed before the first
measurement and are now regression inputs. None of the complete readings
or spellings duplicate the existing 60 references or the published 256
observations. These are exact spelling comparisons. Other spellings may
also be appropriate.

```sh
cargo +ohm test --locked -p tsugu-input --example clauses
cargo +ohm run --locked --release -p tsugu-input --example clauses -- "$MATRIX"
```

Each session enters kana, presses Space and visits each segment with Right.
For each requested cut, a fresh session commits through that focus. If the
cut falls inside a segment, the replay shrinks it first. The probe checks
the committed text against the displayed UTF-16 caret and verifies every
remaining reading. Extra segment boundaries are allowed. “Direct” counts
cuts reachable with Right alone. Exact prefix columns count matching
commits, first with Right alone and then also allowing Shrink.

| Public matrix, Linux release | First | Top 8 | Direct | Exact direct | Exact with resize |
| --- | ---: | ---: | ---: | ---: | ---: |
| Daily | 14/16 | 16/16 | 32/32 | 32/32 | 32/32 |
| Work | 16/16 | 16/16 | 29/29 | 29/29 | 29/29 |
| Technical | 14/16 | 16/16 | 28/30 | 27/30 | 29/30 |
| Total | 44/48 | 48/48 | 89/91 | 88/91 | 90/91 |

The table records the first run. After that run, the predicate hint was
extended to recognize rendaku in compounds containing an ichidan verb.
For めがさめた, both 目覚める (めざめる) and 覚める (さめる) support the
existing 覚め candidate. This changed 目が冷めた to 目が覚めた and raised
first choices to 45/48. The other counts were unchanged. In a separate
comparison of ordered top-16 lists, all 439 other rows across these 48,
the 60 references, 256 published observations and 76 fallback cases
stayed identical. The two cuts requiring Shrink were inside 関数の引数
and 前の状態. The remaining incorrect prefix used 戦闘 instead of 先頭.

The `exact_after_selection` column measures a separate assisted replay.
When the reference is in the first eight options, it cycles to that option
with Space, then repeats navigation, resizing and partial commits along
that candidate's own path. An absent reference contributes no matches.
All 91 requested cuts yielded the expected prefix with this assistance.
The probe uses knowledge of the reference and does not estimate how often
a writer will choose the candidate.

The same example also replays Tab on [24 incomplete phrases](tests/phrase_prediction.tsv).
It checks that direct predictions keep their order, accepts each matching
top-eight option and verifies the original text after cancellation on
a miss. With the public matrix, whole-prefix lookup put five references
first. Completing a word after a particle increased this to 20, with 22
in the first eight. These are development fixtures. They leave the last
word one kana short and do not measure longer-range prediction.

### Long selection replay

A separate replay needs only one already composed reading per line. It
skips blank lines and lines with ASCII, including the source comments.
Pass the stress readings from the same Debian Mozc source as the matrix.
The runner prints counts only and identifies failed checks by line number.

```sh
cargo +ohm run --release --locked -p tsugu-input --example selection_replay -- "$MATRIX" \
  < "$MOZC/src/data/test/stress_test/sentences.txt"
```

Each row cycles through a position among the first eight available
options, then visits segments with Right until their readings cover at
least half of the input bytes. The selected spelling must stay unchanged
as focus moves. A partial commit must emit exactly the prefix through
the UTF-16 caret. Enter must deliver the remaining reading once.
With the public matrix all 9,055 eligible rows passed. Of these, 7,847
used a noninitial candidate, 61 exceeded the 512-byte lattice retention
limit and 8,369 left a nonempty tail to commit. The replay checks editing
consistency. It has no reference spellings or expected boundaries.

### Long reconversion latency

Run the fixed prose check with a compiled dictionary.

```sh
cargo +ohm run --release --locked -p tsugu-input --example reconversion -- "$MATRIX" --long
```

Three selections of 86–92 Japanese characters each run once for warm-up
and 40 times for measurement. The check follows the active reading through
11 Right presses and five Right/Left pairs, resizes the focused segment
and verifies a partial commit. Apple model CI runs this in three fresh
processes using the same compiled dictionary as the edit trials. Each
process reports nearest-rank p50 and p95 in nanoseconds. Earlier timings
below used the next sample when the percentile rank was integral.
Missing workloads or wrong counts fail the trial. A reconversion p95
of 5 ms or higher is reported for each affected run, since hosted load
varies and release qualification requires separate device measurements.

At each reading boundary, words with the same left context can share
the cheapest incoming cost. When a full set of paths beats every existing
path for the destination, the converter replaces them in order. Ties
keep the earlier paths. Across the 9,055 stress readings above, candidate
lists and segment readings and spellings stayed identical in a paired
comparison. Candidate limits cycled through 1, 2, 8, 16, 16, 16, 16, 32, 64.

With the public matrix on a shared Linux x86-64 host, 120 alternating
pairs of optimized builds on the three selections gave these timings.

| Operation | Previous p50 / p95 (ms) | Updated p50 / p95 (ms) |
| --- | --- | --- |
| Reconvert | 5.80 / 10.61 | 4.50 / 7.87 |
| First Right | 0.184 / 0.270 | 0.176 / 0.270 |
| Subsequent Right | 0.024 / 0.121 | 0.024 / 0.129 |
| Extend | 1.05 / 1.58 | 0.93 / 1.20 |
| Fresh top 16 | 3.61 / 5.10 | 2.32 / 3.08 |

The new top-16 lookup was faster in 117 of 120 pairs. CPU contention
matters. A separate run during concurrent stress tests reached 38.7 ms
at p95 for reconversion. Repeat on the target Mac before inferring
interactive latency.

The same check now adds five Right and Left pairs before resizing.
Only the immediately previous segment can reuse its candidate list.
The segment index distinguishes repeated readings. A boundary change,
mutable dictionary access or cancellation discards this state.
In 1,200 paired key presses on the same three selections, alternating
navigation fell from 52.5 to 1.9 µs at p50 and from 258 to 123 µs at
p95. The first Right in a pair sequence still builds a fresh list.
A separate replay of 596 readings and 38 keys each produced identical
candidate lists, selections, readings, carets, preedits and commits.

The converter also compares predecessor groups before merging paths.
For a group with N paths, the most expensive path gives an upper bound
on the Nth cost. A group whose cheapest path costs strictly more cannot
contribute a result. Equal costs still follow the original order. Up to
64 groups use fixed temporary storage. Larger sets use a vector.

On the same public dictionary, 120 alternating reconversion pairs after
the direct record index change measured 5.46 to 4.52 ms at p50 and 10.52
to 8.62 ms at p95. The bound helped in 112 pairs. A separate run including
navigation reached 22.10 ms at p95 under load. Across the 42 readings in
`tests/dictionary_allocations.py`, heap allocation counts were unchanged.
Cumulative requested bytes changed from 8,284,822 to 8,289,742 for N=16.

A destination row now stores spellings together with UTF-8 end offsets.
The 42-reading probe gave these counts over one warm pass with the public
matrix. The requested byte count includes the entire new allocation on
each resize.

| Candidates | Allocations before → after | Resizes before → after | Requested bytes before → after |
| ---: | ---: | ---: | ---: |
| 1 | 15,638 → 9,704 | 1,964 → 1,847 | 1,276,484 → 1,205,326 |
| 8 | 21,099 → 10,166 | 3,276 → 3,429 | 4,708,356 → 4,554,827 |
| 16 | 23,227 → 10,771 | 3,485 → 3,693 | 8,289,742 → 8,110,769 |

In 120 pairs of the long navigation check, a fresh top-16 conversion
fell from 2.01 to 1.87 ms at p50 and 6.79 to 5.95 ms at p95. Reconversion
p95 rose from 12.90 to 15.11 ms in that run and fell from 15.93 to
13.45 ms in a separate reconversion-only run.

### Corrections and reconversion

On Space, an unrecognized reading can get up to three explicit dictionary
alternatives. A recognized prefix followed by unknown kana still qualifies,
so `nihonfo` can offer 日本語 after 日本ふぉ. The search tries deletions and
adjacent swaps first, then substitutions with horizontal QWERTY neighbors,
then common insertions and substitutions. If at least five probes remain,
the first unresolved consonant cluster can take a missing vowel. The
search compares all five vowels by dictionary cost and keeps the first
ordinary suggestion. This lets `shigto` offer 仕事 and `nihong` offer 日本語.
Repeated letters share equivalent probes. Each probe uses the active
romanization rules. The budget is 144 probes per reading of 4–20 lowercase
ASCII letters. The uncorrected result keeps first position. Use
`Session::set_typo_correction(false)` to disable this pass.

An exact dictionary match skips correction. When the reading instead
splits into known words, only double taps and adjacent swaps qualify.
Their suggestions follow all existing options, so Up reaches them in
one to three steps from the initial selection.

Run `cargo run --release -p tsugu-input --example corrections -- MATRIX`
to drop, duplicate or transpose adjacent keys in 40 sample words. This
excludes unchanged spellings, exact dictionary readings and inputs outside
the lowercase length limits. On the Debian Mozc fixture, 559 trials remain.
The target was reachable with up to three arrow keys and Enter in 216
cases initially, 432 after checking split readings and 464 after comparing
missing vowels. Coverage among the first eight increased from 216 to 248.
The example checks each matched commit. These are synthetic errors.

Trials reuse a single reading buffer and skip cursor and identifier work.
The first eligible input or probe builds a shared lowercase trie from
the current rules. It accepts keys up to 21 bytes, the maximum trial after
one insertion. Rule edits invalidate the trie. Standard and SKK input can
reuse it when no rule prefixes another and it covers every trigger starting
with a lowercase letter. Longer, overlapping or mixed triggers keep the
ordered lookup. Both paths use the same nasal and doubled-consonant rules.
Trial order and dictionary candidate limits are unchanged.

A paired Linux x86-64 Ohm release probe compared the original ordered
lookup with the shared trie. Twelve process pairs alternated execution
order. Each process warmed each case 100 times, then measured 10,000
short or mixed calls, 1,500 long calls and 1,000 full sequences per engine.
The table reports medians of per-process p50 times. The input bench
includes the same cases with its standard warmup and sample counts.

| Operation | Ordered µs | Shared trie µs | Faster pairs |
| --- | ---: | ---: | ---: |
| Romanize 24 keys | 2.296 | 0.683 | 12/12 |
| Romanize 192 keys | 17.440 | 3.880 | 12/12 |
| Romanize mixed text | 2.926 | 1.392 | 12/12 |
| Standard 24 key events and flush | 36.041 | 10.630 | 12/12 |
| SKK 24 key events and flush | 12.793 | 5.988 | 11/12 |

These warm CPU samples exclude candidate lookup, UI and model work.

The composer bypasses identifier scanning and ASCII rule lookup for
non-ASCII characters. A separate run used 12 alternating Linux release
process pairs, each with 100 warm-ups. On きょうはにほんごのにゅうりょくをてすとします,
the median per-process p50 for a render (5,000 samples) went from 1.414
to 0.733 µs. Typing the 22 characters and flushing (1,000 samples) went
from 18.003 to 9.793 µs. Moving left then right at the end (2,000 samples)
went from 7.586 to 4.310 µs. A 24-key Latin render was similar at 0.702
and 0.710 µs. These are shared-host measurements.

`Session::reconvert` also accepts an exact selected kanji surface. It looks
up the least costly matching reading, excluding SKK okuri keys. Mapped
dictionaries search the encoded bytes and verify whole matching surfaces,
so lookup does not populate every lazy row. When the whole selection has
no entry, selections of up to 128 UTF-16 units can combine several readings.
The fallback minimizes uncovered ideographs, then word count. When those
tie, it prefers matches that also cover leading hiragana shared by the
surface and reading, then compares lexical cost. Kana are already readable. Penalizing unmatched kana split
午後です into 午 and 後で, yielding うまあとです. The corrected reading is
ごごです. Unmatched text, including lowercase identifiers, stays literal.
Coverage includes 々 and CJK compatibility ideographs. With a cheaper
standalone 時 or 山, the old fallback could leave じ々です or さん﨑です.
The public dictionary now recovers ときどきです and やまざきです. A targeted
replay appended です to 山﨑, 川﨑, 岩﨑, 島﨑, 赤﨑, 時々, 日々, 人々, 我々, 少々,
色々, 次々, 度々, 木々, 続々, 様々, 各々, 野々村, 佐々木, 久々 and 堂々. Matches
to the whole word's dictionary reading plus です rose from 3/21 to 21/21.
This checks consistency with exact lookup, not general reading accuracy.

A second probe applied the same suffix to 68 mixed words. Of the 55 with
exact entries, the number matching the exact reading plus です rose from
36 to 55. Run both consistency checks with the compiled public dictionary.

```sh
cargo +ohm run --locked --release -p tsugu-input --example reconversion -- "$MATRIX" --check-fallback
```

The multi-word fallback includes the connection cost from ID zero
when comparing readings for an independent term. This lets 次 in 次の駅
use つぎ instead of the low-cost suffix じ. Whole-selection exact lookup
still uses word cost alone.

To replay the [Mozc comparison sample](../../docs/references.md), pass
two tab-separated columns on standard input. Only aggregate counts are
printed. These measure exact reading recovery and whether the first
reconverted spelling equals the selection.

```sh
python3 docs/comparisons/mozc_sample.py "$source_dir/evaluation.tsv" | cut -f3,4 |
  cargo +ohm run --locked --release -p tsugu-input --example reconversion -- "$MATRIX" --pairs
```

| Selection set | Reading before | Reading with entry cost | First before | First with entry cost |
| --- | ---: | ---: | ---: | ---: |
| 36 original and 24 extended references | 52/60 | 54/60 | 57/60 | 59/60 |
| Published Mozc sample | 167/256 | 178/256 | 183/256 | 196/256 |

The latter sample gained 18 reading matches and lost seven. First spellings
gained 17 matches and lost four. Ambiguous selections still need context,
and literal katakana can differ from a hiragana reference. These are
reverse-lookup checks, separate from forward conversion scores.

To limit regressions on ambiguous text, the fallback keeps a second
path using lexical costs without the entry penalty in the same scan.
Only when the preferred conversion misses the selected spelling and
the readings differ does it try one more forward conversion. The
alternative must reproduce the complete selection as its first result.
This recovered all four lost first spellings on the 256 cases. Totals
were 181/256 readings and 200/256 first spellings. The 60-case scores
were unchanged. Neither path injects the host spelling into the list.

For a recovered reading of at most 128 UTF-16 units containing full-width
katakana, the session also tries the corresponding hiragana. It uses that
reading only if forward conversion returns the whole selection first,
before adding any script variants. This gives コード a こーど reading
when supported by the dictionary and leaves ambiguous ハシ unchanged
if はし would produce 橋. With this check, the 60 references reached
58 matching readings and 59 first spellings. The published 256 reached
203 and 205 respectively. No previous matches were lost on those sets.
A failed check requires one extra conversion.

The alternate also favors terms whose trailing hiragana match the end
of their reading, after coverage, word count and leading kana. This lets
書く win over 書 plus a literal く when しょく would convert to 食. It
also avoids a duplicated し in the reading of 話しています. On the same
256 selections this raised reading matches to 208 and first spellings to
211, preserving all previous matches. The 60 reference scores held.

The same whole-selection check now applies to katakana on the alternate
path. When the preferred reading misses and the alternate includes a
loanword, this can require one additional forward conversion. For example,
コードを書くので now restores こーどをかくので instead of コードをかくので.
On the pinned dictionary, exact readings for the 256 selections rose
from 208 to 209 while first spellings held at 212. The 60 reference
scores remained at 58 readings and 59 first spellings.

For a kanji subject followed by a separate が, the fallback also checks
whether a compound supports a different verb reading. For example,
雨降り, 降り and 降る support ふり in 雨が降りそうです. The new reading
must convert back to the full selection as the first candidate. Exact
whole selections and explicit readings of the verb retain priority.
The 60 references reached 59 readings and 59 first spellings. The 256
Mozc examples stayed at 209 and 212. A development check combined 雨が
and 雪が with 降 plus each of りそうです, り始めた, ります, りました,
りません, り続ける, る, るそうだ, るかも and るので. Correct readings
rose from 8 to 16 of 20 and first spellings from 14 to 18.

When a noun reading would repeat a kana immediately before ます, ました
or ません, the fallback checks the continuative and plain verb forms.
For 足しました, 足し and 足す support たしました over あししました.
This also requires the original selection to rank first and respects
registered readings. The Mozc reading count rose from 209 to 210 of 256.
First spellings held at 212 and the 60 references stayed at 59 and 59.
In a development check of 40 stems with ます, ました, ません and
ませんでした, reading matches rose from 150 to 154 of 160 and first
spellings held at 142. 貸します and 下ろします still miss because their
expected spellings rank second.

For んだ and んで, a repeated ん can also indicate a hidden verb.
When the dictionary contains both 選ん and 選ぶ, the converter tries
えらんだ before building a full candidate list for せんんだ. A matching
plain form must end in ぬ, ぶ or む. The full original selection must
still be the first forward candidate. When a proposed reading has
already failed this check the fallback skips a duplicate attempt.

In the 8,916 stress selections one result changed. The reading of 産んで
changed from さんんで to うんで and the original spelling ranked first.
For the 88-character example containing 選んだ in the long check,
thread CPU time fell from 6.06 to 2.98 ms at p50 and 8.80 to 4.47 ms
at p95 in 80 alternating pairs. Elapsed p95 was 24.49 and 13.25 ms
respectively on that busy Linux host.

The fallback groups possible word starts by a UTF-8 continuation byte,
then checks the whole surface before allocating a term. A Linux release
probe counted cumulative allocator requests for a warm reconversion and
flush, including forward candidate generation. For a selection containing
U+4E00 through U+4E7F in order, requests fell from 5,830,714 to 3,454,010
bytes. Across the 60 reference selections they fell from 12,103,897 to
11,823,073 bytes. Readings and first spellings were byte-identical across
all 60 references, 256 published observations and 76 fallback probes.

No selection history is required. Selected text is already composed, so
lowercase words and punctuation bypass raw-key conversion and typo probes.
Only an untouched Space conversion accepts background ranking or suggestions.
Navigation closes the request even when the cursor wraps back to the first
candidate. Callers still need to check generation and session identity.

The initial reverse index collected row numbers by first kanji during
validation. Selections containing a kanji used those rows for lookup. For the compiled
[public dictionary](../../docs/dictionary-evaluation.md), compare with the
full scan at `8ca98d4` using the same example in both builds:

```sh
CARGO_PROFILE_RELEASE_LTO=false cargo +ohm run --locked --release \
  -p tsugu-input --example reconversion -- "$MATRIX"
```

Three alternating pairs of Linux processes each discarded one warm-up,
then measured 31 reconversions per selection. Results are medians of
per-process percentiles in microseconds. Builds ran concurrently on the
host, so these timings include variable scheduler delays.

| Selection | Scan p50 | Indexed p50 | Scan p95 | Indexed p95 |
| --- | ---: | ---: | ---: | ---: |
| 今日 | 7,467 | 53 | 23,548 | 115 |
| 今日は日本語です | 81,754 | 1,028 | 206,828 | 6,631 |
| 東京大学のcargo🦀謎 | 59,899 | 1,830 | 116,099 | 7,077 |
| 本日の打ち合わせは午後です | 43,172 | 1,346 | 96,109 | 6,528 |

Median process RSS sampled just after opening increased from 78,008 to
82,044 KiB. Median open time went from 339 to 357 ms. The ranges overlapped
(258–609 and 325–532 ms). These figures exclude host application rendering.

The index now keeps a separate bucket when the first kanji follows a
prefix. Whole-word lookup for `API仕様` checks prefixed entries under 仕,
while fallback segmentation also checks a prefixed bucket if hiragana
immediately precede the kanji. This keeps ご飯 together in ご飯です while
leaving Latin prefixes literal.
For a surface without kanji, `Dictionary::reading_for` uses a byte scan.
`Session::reconvert` skips that lookup and keeps the host text as-is. In six alternating
Linux process pairs (release builds on a shared host, same warm-up and
sample counts), median open time rose from 492 to 597 ms. Median per-process
p50 lookup times including candidate generation changed as follows.

| Selection | Leading kanji index only (µs) | With prefix buckets (µs) |
| --- | ---: | ---: |
| APIの変更 | 9,680 | 285 |
| この問題を確認します | 13,508 | 626 |
| cargoで日本語を入力 | 14,997 | 741 |

For mapped lexicons of at least 16 MiB, the leading U+4E00–U+9FFF
buckets now use direct indexing. Other ranges and mixed prefixes keep
sparse buckets. With the public dictionary in 68 alternating pairs of
Linux release processes, median open time went from 361 to 330 ms and
median RSS just after opening from 82,556 to 82,644 KiB. The direct
index was faster in 41 pairs. The host was busy and the ranges overlapped
(163–1,720 and 151–1,978 ms), so these figures are indicative only.

The reverse index now holds the byte offsets of validated records so
a matching kanji need not load unrelated homophones. For a tied reading,
it checks which matching kanji would have reached the row first under
the previous index. Registered preferences still take priority. For
8,916 stress selections of up to 128 UTF-16 units, recovered readings,
preedits and candidate lists stayed identical. The check used the source
line if it contained a unified ideograph and its top conversion otherwise.

After releasing unused index capacity, live Rust heap allocations just
after opening the public dictionary fell from 23,857,940 to 23,233,248
bytes, excluding the anonymous mapping. In 120 alternating pairs on
the long selections above, the new index was faster in 107 pairs.
Median reconversion changed from 6.92 to 5.40 ms and p95 from 22.33
to 17.56 ms. A separate run under heavier contention reached 96.69 ms
at p95. The shared Linux host gives no assurance of a 5 ms response.

For a mapped record region of at most 64 MiB, the reverse index now
uses the six spare bits of each byte offset to filter by the character
after the first kanji. A terminal kanji has its own tag. Different
continuations may share a tag, so a match still requires checking the
actual surface. Larger regions keep unmodified offsets. The file format
is unchanged.

In eight warmed passes over the 293 kanji-bearing selections from the
60 and 256 reference groups, exact reverse lookup improved in 2,278 of
2,344 pairs. Median lookup fell from 7.66 to 1.97 µs and p95 from 47.65
to 9.17 µs. Live Rust heap size after opening stayed at 23,233,248 bytes.
The long navigation check measured median reconversion at 4.15 and
3.14 ms respectively, with p95 at 7.51 and 5.83 ms. Another experiment
timing reconversion alone reached 26.51 ms at p95 under concurrent load.
Three consecutive runs of the final `--long` executable in new processes
measured p95 at 5.76, 3.97 and 4.10 ms respectively. Each process warmed
the dictionary once per selection and took 120 samples. The first run
exceeded 5 ms, so the threshold was not met consistently.

`Dictionary::import_mozc_connections` accepts a UTF-8 single-column matrix
with dimension 1–4096 followed by exactly that many squared integer values.
An explicit `connect` overrides a matrix cell. A malformed update leaves
the previous matrix in place. See [measured comparisons](../../docs/references.md).

### Subject and object context

The lexical scorer uses a noun plus the continuative form of an ambiguous
verb as evidence only when the cheapest dictionary compound spells that
noun the same way. Both が and を must be separate, unchanged particles
when used in this rule. For example, a 波打ち entry can favor 波が打つ
over 波が撃つ. The scorer reduces a positive cost by one third, keeps
the other alternatives and never synthesizes a new dictionary edge.

Extending the object rule to subjects corrected six first choices among
23 exploratory readings, covering 雨 and 雪 with 降る, 降ります and
降りそうです. The remaining 17 first choices were unchanged. With the
public matrix, all 36 original references and 196 of the 256 historical
Mozc strings still matched. The separate 24-case cohort improved from
22 to 23 dictionary first choices and from 21 to 22 ordinary session
commits without a literal word list. These are development comparisons.
