# M4 conversion with the public Mozc lexicon

The [offline probe](../tests/real_dictionary.py) measures Tsugu's own dictionary
conversion. It uses the ten Mozc dictionary shards with either word costs alone
or word costs and the 2,662 × 2,662 connection matrix. The small bundled lexicon
serves as a control. See the [reference comparisons](references.md) for the
separate Mozc engine replay.

## Frozen cases

The 36 hand-written inputs and expected strings were fixed before the first
run. They are separate from the project smoke, golden and neural fixtures.
There are 12 everyday phrases, 12 technical phrases and 12 Japanese phrases
with a literal developer identifier. The last group includes mixed case,
underscores, a Rust path and a dotted filename. No candidates or reference
strings were sampled from the downloaded dictionary. Vocabulary overlap is
expected. This small, deliberately balanced test cannot estimate real-world
adoption, personalized quality or accuracy on unrestricted prose.

The probe copies each compiled dictionary to a fresh private profile.
No overlays, personal history or models are configured. The CLI receives
each reading followed by Space and Return. A second Return separates
committed rows. The daemon receives the same readings over standard I/O.
Exact scores compare the full string with one reference per row. A different
valid spelling can count as a miss. The daemon returns at most eight
distinct alternatives. This is a different candidate budget from the
standard IME's 16. Literal identifier preservation checks only the initial
ASCII run, independently of the rest of the conversion.

## Results

All four runs gave identical quality counts. The daemon's first-candidate
hit counts matched the CLI commit hit counts in each group.

| Dictionary | Everyday top 1 | Technical top 1 | Mixed top 1 | Total top 1 | Daemon top 8 | Identifiers preserved |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Bundled sample | 0/12 | 0/12 | 1/12 | 1/36 | 1/36 | 12/12 |
| Mozc words | 1/12 | 0/12 | 2/12 | 3/36 | 6/36 | 12/12 |
| Mozc words and matrix | 11/12 | 12/12 | 12/12 | 35/36 | 36/36 | 12/12 |

Daily case 11 was the only first-choice miss with the matrix. Its reference
was available among the eight candidates. The large difference between the
two compiled profiles supports importing the connection matrix alongside
this dictionary. No costs or lexical entries were tuned on these cases.

Each run starts a new daemon for each profile, warms up once on all 36
cases, then measures five passes (180 serial requests) and verifies stable
candidate order. Timings include JSON encoding, pipes, daemon scheduling,
history lookup, conversion and decoding. They exclude process startup,
dictionary loading and UI work. These are nearest-rank percentiles from
four release runs on a shared Linux x86-64 AMD EPYC 9V74 using Ohm
1.100.0-18 and mold. Other builds could run on this host.

| Dictionary | Run p50 values (ms) | Run p95 values (ms) |
| --- | --- | --- |
| Bundled sample | 0.041, 0.049, 0.090, 0.336 | 0.835, 0.146, 0.239, 0.836 |
| Mozc words | 0.651, 0.578, 0.620, 0.654 | 1.246, 1.157, 1.087, 1.087 |
| Mozc words and matrix | 1.370, 1.252, 1.325, 1.118 | 16.029, 3.528, 8.446, 4.076 |

The matrix workload exceeded 5 ms p95 in two of four runs. Measure the
converter separately from IPC and repeat on the intended Mac before
claiming the latency goal.

## Reproduction

Use a local copy of the [Debian Mozc source archive](https://deb.debian.org/debian/pool/main/m/mozc/mozc_2.29.5160.102+dfsg.orig.tar.xz)
and review its license notices. Set `MOZC_ARCHIVE` to the file. Its SHA-256
for this run was `267432a38286dfcf04614a4874c38a723c1cfe85d3bfc64e27a83efadc0b184f`.
No source entries, compiled assets or captured candidate lists are included.
Run from the repository root with Cargo dependencies already cached.

```sh
set -eu
work=$(mktemp -d)
tar -xJf "$MOZC_ARCHIVE" -C "$work"
src=$(find "$work" -type d -name dictionary_oss -print -quit)
cargo +ohm build --offline --locked --release -p tsugu-completion --bins
bin="${CARGO_TARGET_DIR:-target}/release"
cat "$src"/dictionary??.txt | "$bin/tsugu" compile mozc "$work/plain.bin"
cat "$src"/dictionary??.txt | "$bin/tsugu" compile mozc "$work/matrix.bin" "$src/connection_single_column.txt"
python3 tests/real_dictionary.py --plain "$work/plain.bin" --matrix "$work/matrix.bin"
```

Both compiles processed 1,334,166 source rows. The probe prints checksums
for comparison. For an existing compiled matrix profile the `--plain`
argument is optional.

| Profile | Bytes | SHA-256 |
| --- | ---: | --- |
| Words | 59,884,368 | `8c73fa4f124081d8bed116d446c96a071201bb9a51749fa22f90d060bdc82b7f` |
| Words and matrix | 88,229,346 | `f8436e75eadf6e39be3b5c46db180c36ff376c0ec38c987f55b149b4e90aa493` |

## M14 process startup and resident memory

To isolate the conversion engine from daemon scheduling, run the optional
profile mode on Linux or macOS. It accepts the checksums in the table above.
After compiling the dictionary, build only the measurement worker. The
same commands work with standard Cargo in CI by omitting `+ohm`.

```sh
cargo +ohm build --locked --release -p tsugu-input --example dictionary_profile
python3 tests/real_dictionary.py --profile --matrix "$work/matrix.bin"
```

Add `--plain "$work/plain.bin"` for the word-cost control. Each JSON line
contains only numeric fields for one new worker process. Format 1 is the
control and format 2 includes the matrix. Each format runs three times.

- `open_ns` times `Dictionary::from_profile` in a fresh process with a private
  copy of the compiled file. The parent copies and checksums the file before
  starting the worker. Expect a warm filesystem cache. Launch and copying
  time are outside the measurement.
- `before_rss_kib`, `open_rss_kib` and `warm_rss_kib` are resident snapshots
  from `ps` while the worker waits before opening, after opening and after
  all conversions. They include the worker, dictionary and live session
  where applicable. They do not measure peak memory or a full IMK process.
- The first request times prefix enumeration, top-eight dictionary
  conversion and standard input in that order on the same reading. Each
  stage can benefit from previous lookups. The commit timer includes every
  character event, Space, and Enter, with 16 dictionary candidates and
  default typo correction. It excludes host rendering, IPC and neural work.
  The worker verifies that Enter commits the selected preedit exactly.
- After one pass through the frozen 36 cases, each of the next five passes
  contributes 36 measurements per stage. Times are integer nanoseconds.
  Warm percentiles use nearest rank over 180 observations per worker.

Before loader optimization, three fresh workers per format ran on the shared
Linux x86-64 AMD EPYC 9V74 with Ohm 1.100.0-18 in release mode. Other jobs
ran concurrently. Values in the last three columns are ranges of per-run p95s.

| Format | Open (ms) | Open RSS (MiB) | Warm RSS (MiB) | Prefix (µs) | Convert (ms) | Commit (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 168–758 | 86.4–86.5 | 87.3 | 27.6–31.8 | 0.551–0.628 | 0.806–0.911 |
| 2 | 218–568 | 140.5–140.6 | 141.3–141.4 | 27.7–40.3 | 0.782–2.642 | 1.122–2.552 |

First conversion with the matrix took 0.514–1.291 ms. Its warm p99 reached
6.170 ms in one worker. These figures isolate process and dictionary costs.
Apple Silicon and real application measurements remain separate checks.

### Loader comparison

The original loader held the full byte image and a decoded 2,662²-element
matrix at the same time. Streaming the matrix into its final storage before
mapping the remaining lexicon avoids retaining a second 28,344,976-byte
copy. The final implementation also buffers file reads and validates identical
adjacent UTF-8 keys once per run of identical bytes. Every surface and the
ordering of keys and costs still undergo validation.

For the pinned matrix, six rounds alternated the order of three release
workers (original, streamed, final, then reverse). All workers used the same
private input, one process at a time. These are medians of the six opens,
RSS snapshots, and per-process warm p95s on the same Linux machine.

| Loader | Open median (ms) | Open range (ms) | Open RSS (MiB) | Warm RSS (MiB) | Convert p95 (ms) | Commit p95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Original | 350.4 | 226–539 | 140.55 | 141.36 | 0.931 | 1.176 |
| Streamed | 239.6 | 167–659 | 113.53 | 114.33 | 1.011 | 1.236 |
| Streamed, buffered, distinct-key validation | 204.1 | 167–334 | 113.53 | 114.32 | 1.161 | 1.321 |

The RSS reduction was consistent across runs. Startup times overlapped on
the shared runner, and warm latency was higher in this final sample. Avoid
extrapolating a fixed speedup. Direct replay with the final library retained
35/36 standard commits, 35/36 dictionary first choices, 36/36 top-eight
references and 12/12 identifiers. Tests also exercise every truncation
of a small matrix fixture, invalid UTF-8, decreasing costs on equal keys,
trailing bytes, source truncation after opening and byte-for-byte re-export.

## Pinned quality gate

Run `python3 tests/real_dictionary.py --gate --matrix "$work/matrix.bin"`
with the release CLI and daemon. The gate accepts only the matrix SHA-256
above. It requires all 36 CLI commits and all 36 daemon first
candidates to match, 36/36 references in the daemon's first eight
candidates, and all 12 initial identifiers intact. The conversion timings
are diagnostic and cannot compensate for missed quality thresholds.

## Object and verb ambiguity

The pinned matrix previously missed daily item 11. At a standalone を,
use the cheapest incoming lexical context and look up a nominal compound
of that word and the following godan verb's continuative form. When the
best compound spells both parts consistently, reduce the matching existing
positive verb cost by one third. Lookup is shared by homographs. The rule
cannot add a surface or lower an explicit zero cost.

With this change, a local release replay of the pinned matrix matched all
36 first choices and all 36 session commits. A separate 256-case historical
Mozc comparison stayed at 193 matching first choices with no changed
outputs. The public 36 cases informed this optimization. These numbers
measure regression coverage and do not estimate unseen personal accuracy.

## Sorted-key and repeated-input measurements

Use validated UTF-8 bytes for lower-bound comparisons. Stop looking for
longer readings only when both the overlay and sorted base rule them out.
An unchanged reading can reuse the final lattice row only for the same
dictionary allocation and candidate limit. Recompute terminal costs and
retain the same ordering for ties.

On a shared Linux VM, four alternating pairs of Ohm release runs used the
pinned 1.33 million entry matrix. Each process made five passes, discarding
the first. The table shows medians of per-process medians.

| Operation | Samples per pass | Before (µs) | After (µs) |
| --- | ---: | ---: | ---: |
| Exact lookup | 2700 | 1.911 | 0.174 |
| Prefix enumeration | 900 | 16.008 | 1.272 |
| Unchanged long reading, top eight | 50 | 900.4 | 16.8 |

These three operations improved in each pair. Fresh whole-sentence timings
were noisier. A differential replay on 298 inputs matched the ordered top
16, segmentation, prefix and prediction outputs before and after this
optimization. This comparison includes the object hint on both sides.

## Reusing displaced lattice nodes

When a full destination bucket receives a better predecessor, remove its
worst path first. Reuse the allocation only if Arc grants exclusive access.
The sorted cost cutoff preserves earlier ties. Replaying 298 inputs before
and after recycling preserved 8-best and 16-best output, segmentation,
prefix matches and predictions. Ranking all predecessors before allocating
was also tested and showed no consistent timing gain.

Run `cargo +ohm build --release --locked -p tsugu-input --example dictionary_allocations`
then `python3 tests/dictionary_allocations.py --matrix "$work/matrix.bin"`.
The standalone example counts system allocator requests across 36 pinned
and six longer readings. Each column was reproducible over three warmed
passes on Linux with Ohm and mold. The baseline uses d11fd5e.

| Limit | Allocations before → after | Resizes before → after | Bytes requested before → after |
|---:|---:|---:|---:|
| 1 | 36,938 → 21,255 | 238 → 238 | 2,448,179 → 1,319,003 |
| 8 | 196,167 → 68,725 | 13,082 → 7,465 | 14,905,960 → 5,011,160 |
| 16 | 365,308 → 117,287 | 20,486 → 14,964 | 28,630,985 → 9,359,841 |

These totals include the full requested size on each resize. They measure
allocator traffic. Resident memory and wall time require separate tests.

## Overlapping compounds

A one-kana modifier before a long compound can be mistaken for an isolated
particle. Consider an alternate path only when the modifier, shared noun
and both overlapping compounds have lexical support. Preserve a kana
modifier if its shorter spelling is attested. Preserve explicit whole-word
overrides. This check matters for polite prefixes. An earlier version
changed two such spellings on a separate 31-case diagnostic.

After adding that check, only the intended compound changed on those 31
cases. All 36 pinned first choices remained correct. Agreement with 256
historical Mozc first choices rose from 193 to 196 with three gains and
no losses. Of the remaining 60 differences, 36 references ranked 2–8,
three ranked 9–16, one appeared only as a fallback and 20 were absent.
The examples informed development, so the score measures regression
behavior. It cannot estimate agreement on unseen writing.

## Dictionary residency

Separate dense 32-bit offsets from decoded words. A lookup allocates
decoding cells in groups of 32 readings on demand. Keep connection costs
in signed 16-bit storage while representable and switch losslessly to
32-bit storage on the first outlier. The binary format remains unchanged.
Round-trip export of the pinned 1,334,166-entry dictionary reproduced its
SHA-256. Tests cover both ends of the signed range and a late switch.

On Linux with Ohm release builds, 24 alternating process pairs used the
same pinned matrix, including 12 pairs with single-CPU affinity requested.
Median RSS just after opening fell from 116,224 to 77,756 KiB and warmed
RSS from 117,012 to 78,768 KiB. Every pair used less memory. The open
median moved from 309.9 to 297.4 ms but only 14 of 24 pairs opened faster.
The median of per-process conversion p95 values fell from 1.899 to
1.292 ms and commit p95 from 2.514 to 1.652 ms. Commit p99 varied from
5.917 to 6.033 ms across the two medians. Treat residency as the
reproducible improvement. Measure the installed IME and daemon separately.

## Editing mixed text and retiring rows

Run `cargo +ohm run --release --locked -p tsugu-input --example dictionary_edits -- "$work/matrix.bin"`.
This replays 53 mixed characters, segment focus, cancellation, three
insertions with reconversion, rollback and a final commit. Timing excludes
the first eight traces. Every one of the next 100 traces must restore
identical output and commit the selected text.

First, reuse the existing lattice for initial segmentation and keep the
whole reading when focusing a shorter segment. Four alternating Linux
release pairs reduced the median right-focus p95 from 4405 to 65 µs
and left-focus p95 from 1137 to 83 µs. Both improved in every pair.

Then replace individually owned paths with row-local indices. Each
candidate refers strictly backwards to a finalized predecessor. Overwrite
only an unexpanded losing slot. Discard invalidated suffix rows together.
For inputs over 512 bytes retire completed buckets and compact wider
rows after all outgoing edges have been considered. The 4096-byte bound
and literal fallback remain in force. The before/after replay matched
ordered 1-, 8- and 16-best output, segmentation and edits for 42 pinned
or mixed inputs plus three long synthetic readings.

| Operation | p50 µs before → after | p95 µs before → after | p99 µs before → after |
| --- | ---: | ---: | ---: |
| Enter | 398 → 102 | 770 → 217 | 1794 → 635 |
| Initial Space | 2144 → 1627 | 5863 → 4886 | 9618 → 9038 |
| Space after editing | 745 → 583 | 2208 → 1889 | 6362 → 4975 |

These are medians of per-process percentiles over ten alternating pairs
with the focus change applied to both builds. Enter improved in every
pair at p50 and eight pairs at p99. Edited Space p99 improved in only
five pairs. A median below 5 ms does not guarantee that every run passes.
At 16 candidates the 42-reading allocation probe fell from 117,287 to
25,506 allocations, 14,964 to 6,832 resizes and 9.36 to 8.71 MB requested.

## Ordered predecessor batches

The first source bucket can fill an empty destination in one pass. A
single transition adds the same cost to every path in that source bucket.
For later buckets, begin each search just after the previous insertion.
Reset the search to the start when the source context changes. The
[local proof](../verification/bucket.rs) models stable ties, the capacity
bound and the skipped prefix. A regression test interleaves tied paths
from two contexts while changing the requested limit.

Against 344c22a, ordered top 1, 8 and 16, segmentation and cached edits
matched on the 42 allocation cases plus 875-, 1,250- and 2,750-byte
repetitions of the mixed input. For each limit, insert と at the start,
at the character boundary at or before the byte midpoint, and at the end.
After each insertion and its rollback, compare cached results with fresh
conversion. The allocation probe gave identical counts on three warmed
passes per build.

| Limit | Allocations in both | Resizes before → after | Requested bytes before → after |
| ---: | ---: | ---: | ---: |
| 1 | 15,661 | 1,968 → 1,968 | 1,284,406 → 1,284,406 |
| 8 | 22,111 | 4,719 → 4,451 | 4,873,379 → 4,848,611 |
| 16 | 25,506 | 6,832 → 6,290 | 8,706,770 → 8,613,554 |

### Paired time measurements

A separate Ohm release harness linked both versions into one Linux
process and opened the pinned matrix once per version. Each of eight
processes discarded 20 paired traces and measured 200, alternating which
version ran first on every trace. Both versions had to return identical
candidate lists and commits. The harness used the 53-character reading
from `dictionary_edits`. In a fresh Standard session, type the reading,
press Space, cancel, move left 12 positions, insert あ, press Space and
commit. Independently, cycle through the 42 allocation readings with a
fresh 16-best conversion. Every fifth trace also converts seven copies
of the mixed reading joined without a separator (875 bytes), including
the cost of building the repeated string. This exceeds the 512-byte
prefix reuse limit.

Each time is the median of eight per-process percentiles in microseconds.
The paired count is the number of individual observations where the
optimized code took less time. The harness truncated each per-process
percentile to whole microseconds before aggregation.

| Operation | Faster pairs | p50 µs before → after | p95 µs before → after |
| --- | ---: | ---: | ---: |
| Initial Space | 979/1,600 | 2,212.5 → 1,960.5 | 8,326 → 8,587 |
| Space after editing | 1,059/1,600 | 752 → 677.5 | 3,855.5 → 3,644 |
| Enter | 942/1,600 | 105.5 → 98 | 511.5 → 512 |
| 42-reading rotation | 1,071/1,600 | 551.5 → 500 | 4,708.5 → 3,494.5 |
| 875-byte reading | 235/320 | 14,151.5 → 11,913.5 | 56,472.5 → 41,168 |

The long reading improved at p50 and p95 in seven of eight processes.
Initial Space improved at p50 in seven processes but at p95 in only three.
Its combined p95 rose by 261 µs and exceeded the provisional 5 ms target
in both versions. An earlier four-pair run with separate processes showed
the opposite direction at p95. The release build and inference checks had
ended before the paired run, but VM contention persisted. Treat the median
speedup as the more consistent result. Repeat the tail measurements on an
idle target Mac before changing candidate budgets or claiming a latency
guarantee.

## Separate sentence and identifier cohort

Run `python3 tests/real_dictionary.py --extended --matrix "$MATRIX"` with
the same compiled public dictionary. These 24 synthetic cases were fixed
before the first additional run. They are now regression data. Keep them
separate from the original 36 cases and from private daily-use samples.

The first replay matched 19 of 24 commits and preserved five of eight
identifiers. The dictionary alone matched 22 first choices and included
all 24 references in its top eight. Internal separators in paths and
numbered identifiers accounted for two of the three additional misses.
After preserving those separators, a Linux debug replay matched 21 commits
and seven identifiers. A second fresh CLI session with only `main` in the
literal word list matched 22 commits. The test checks that no other row
changes. The remaining differences were 振りそう instead of 降りそう after
雨が and a digit instead of a kanji numeral in a time expression. The
latter is a formatting preference. Do not adjust the reference to hide it.

The later subject-particle change uses an existing compound spelling as
weak evidence for a predicate after が. The release replay now matches
22/24 unconfigured commits and 23/24 dictionary first choices. The one-word
profile matches 23/24. A second experiment with an explicit 三時 preference
also resolved the numeral difference. Keep that post-hoc preference out of
the benchmark. Both configurations preserved the original 36/36.

Apple model CI adds `--gate` to the extended replay. It checks each
previously correct commit and first choice separately and requires all
24 references in the top eight. Only sentence 02 permits a different
first choice or commit. Mixed case 01 permits a different unconfigured
commit but must match once the literal word list is enabled. A newly
correct row cannot compensate for a regression on another row.
