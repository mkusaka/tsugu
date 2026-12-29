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
