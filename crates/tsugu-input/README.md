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
syllabic n separately. Movement and deletion operate on completed input units
and pending ASCII keys. Movement, deletion and segment resizing
preserve extended grapheme clusters, including combining kana marks, flags,
skin tones and joined emoji. Completed romanization units remain atomic.

- Standard conversion begins with Space. Tab searches reading prefixes.
  Space and Down cycle forward. Up cycles backward. Enter commits.
  Escape returns to the original composition, then cancels it.
- Left and Right in conversion focus a lexical segment of the lowest-cost
  path. Resize with Shrink or Extend and commit through the focus with
  CommitSegment. The remaining reading stays editable. These are logical
  actions, and frontends choose their physical bindings.
- SKK uses uppercase to start a reading, another uppercase to mark okuri,
  and Space for exact lookup. Type `KaKu` for 書く, then Space for 描く.
  An unknown reading or another Space after the last candidate opens
  registration. Enter saves the typed surface and Escape returns to reading.
  A host can consume the registration once via `take_registration`.
  Use `q` for katakana, `l` for ASCII and `/` to start a numeric reading.
  Registration currently accepts literal and kana input without recursive
  nested conversion. Full DDSKK commands and Lisp evaluation are excluded.
- `reorder_candidates` only moves existing standard candidates. Asynchronous
  callers must guard it with their own session and revision checks.

## Dictionary and scoring

The tiny bundled lexicon is synthetic. Import UTF-8 SKK headwords and plain
candidates or Mozc-style tab-separated reading, left ID, right ID, integer
cost and surface fields. SKK annotations, conditional okuri blocks and Lisp
expressions are excluded. Export omits unrepresentable entries. Use
`write_to` and `read_from` for lossless word costs and connection edges.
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

Lattice nodes keep the cheapest paths for each right ID. Each edge adds
the previous right to current left transition cost and the word cost.
ID zero handles sentence ends. Missing transitions cost zero. An unknown
grapheme is always reachable at cost 20,000. Output strings are deduplicated
after bounded search, so equivalent paths can yield fewer candidates than
requested. Search is capped at 64 paths per context and text over 4,096
bytes passes through. Lexical units approximate phrase boundaries until
a language-specific phrase model is available.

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

The deterministic stress test runs 50,000 input events. The separate
`verification` workspace contains a bounded UTF-16 round-trip proof harness.
Run `cargo kani` there and record results separately. Run
`cargo +nightly fuzz run events` and `cargo +nightly fuzz run dictionary`
from this crate with cargo-fuzz installed. Both libFuzzer targets also ran
5,000 uninstrumented smoke iterations locally. This only checks basic
execution, without sanitizer or coverage evidence.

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

### Corrections and reconversion

On Space, a failed standard reading can get up to three explicit dictionary
alternatives from adjacent swaps, deletions and common substitutions or
insertions. A probe uses the active romanization rules. The budget is 144
probes per reading of 4–20 lowercase ASCII letters. The uncorrected result
keeps first position. Use `Session::set_typo_correction(false)` to disable
this pass.

Trials reuse a single reading buffer and skip cursor and identifier work.
The first probe builds a shared lowercase trie from the current rules.
It accepts keys up to 21 bytes, the maximum trial after one insertion.
Rule edits invalidate the trie. Ordinary input keeps the full rule table,
including longer and nonalphabetic triggers. Both paths use the same
nasal and doubled-consonant rules. The index only changes how each trial
is rendered. Trial order and dictionary candidate limits are unchanged.

`Session::reconvert` also accepts an exact selected kanji surface. It looks
up the least costly matching reading, excluding SKK okuri keys. Mapped
dictionaries search the encoded bytes and verify whole matching surfaces,
so lookup does not populate every lazy row. No segmentation is attempted
on an unknown selection.

`Dictionary::import_mozc_connections` accepts a UTF-8 single-column matrix
with dimension 1–4096 followed by exactly that many squared integer values.
An explicit `connect` overrides a matrix cell. A malformed update leaves
the previous matrix in place. See [measured comparisons](../../docs/references.md).
