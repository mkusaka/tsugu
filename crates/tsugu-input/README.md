# Tsugu input core

The crate owns no files, threads, OS handles or network clients. Create one
`Session` per client. Send a key, apply the returned commit once, then replace
the marked text with the preedit. A false `handled` means the host should
process the key. The cursor is measured in UTF-16 units. Switching engine or
mode flushes pending input. The host must invalidate outstanding suggestions
when a document, focus, selection or composition changes.

## Editing model

The composer retains raw UTF-8 plus a byte cursor. It derives roman input
spans from `src/romaji.txt` and handles doubled consonants and ambiguous
syllabic n separately. Movement and deletion operate on completed input units
and pending ASCII keys. Unicode scalar boundaries are enforced. Grapheme
clusters such as joined emoji can span multiple editing units.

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
The binary format starts with `TSGD`, version byte 1, then records with an
8-bit tag. Edge (1) and word (2) records contain two little-endian u16 IDs
and a little-endian i32 cost. A word also carries reading and surface as
UTF-8 strings prefixed by little-endian u16 byte counts. Tag 0 ends the file.

Build with an ordered map, then call `compact` before sharing a dictionary.
Binary loading already does this. The compact index stores a sorted base
plus a mutable overlay. A registration clones only the overlay and affected
reading. Both prediction and serialization merge ordered ranges. This safe
implementation loads the index into memory. Memory mapping, FST comparison
and full-scale production dictionary profiling remain open.

Lattice nodes keep the cheapest paths for each right ID. Each edge adds
the previous right to current left transition cost and the word cost.
ID zero handles sentence ends. Missing transitions cost zero. An unknown
scalar is always reachable at cost 20,000. Output strings are deduplicated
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
Run `cargo kani` there. Its proof has not been executed here. Run
`cargo +nightly fuzz run events` and `cargo +nightly fuzz run dictionary`
from this crate with cargo-fuzz installed. Both libFuzzer targets also ran
5,000 uninstrumented smoke iterations locally. This only checks basic
execution, without sanitizer or coverage evidence.

## Measurements

The benchmark warms up with 1,000 operations, then reports 10,000 timed
samples on a shared Linux x86-64 AMD EPYC host. It adds 200,000 synthetic
readings to the bundled sample and requests 16 conversion alternatives
for にほんごにゅうりょくのてすと. Timings include result destruction.
These numbers cannot establish Apple Silicon latency, power or memory.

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
