# Reference review and differential tests

The evaluation unit is a sequence of key events, a fixed dictionary and a
committed result. Use public synthetic data in CI. Keep real documents, personal
registrations, corrections and text fragments outside version control.

## Implementation choices

| Reference | Observation and experiment | Upstream licensing signal |
| --- | --- | --- |
| [Mozc](https://github.com/google/mozc#license) | Separate conversion behavior from vocabulary. The importer retains word costs and left/right IDs. Compare segmentation and top results on a fixed reading set before tuning costs. | Google's own source uses BSD-3-Clause. [Dictionary notices](https://github.com/google/mozc/blob/master/src/data/dictionary_oss/README.txt) vary by component. |
| [Akaza](https://github.com/akaza-im/akaza) | Rust implementation with word bigrams and skip-bigrams. Compare a personal correction set with and without context before adding a second statistical scorer. | MIT project. Check data sources independently. |
| [azooKey](https://github.com/azooKey/azooKey) and [its converter](https://github.com/azooKey/AzooKeyKanaKanjiConverter) | Keep neural scoring replaceable. Compare token IDs, logits and ranked strings separately so tokenizer drift is visible. | MIT projects. Weight licenses are independent. |
| [CSKK](https://github.com/naokiri/cskk) | Replay direct kana, uppercase reading, candidate cycling and okuri through a separate executable. | [Crate 3.1.4](https://crates.io/crates/cskk/3.1.4) declares GPL-3.0-or-later. No CSKK dependency in Tsugu. |
| [macSKK](https://github.com/mtgto/macSKK) | Sandbox restrictions and registration tests inform the macOS trial. Check focus loss and cancellation mid-registration on the actual desktop. | GPL-3.0 repository. No code imported. |

For [SKK dictionaries](https://github.com/skk-dev/dict), inspect the specific
dictionary's terms and encoding. Candidate model cards include
[zenz-v3.2-small-gguf](https://huggingface.co/Miwa-Keita/zenz-v3.2-small-gguf)
(CC BY-SA 4.0) and
[Qwen2.5-Coder-1.5B](https://huggingface.co/Qwen/Qwen2.5-Coder-1.5B)
(Apache-2.0). These are evaluation options. Check the actual revision, notices,
tokenizer and weight conversions before selecting or redistributing any
artifact. No third-party weights or dictionaries are needed for this comparison.

## CSKK comparison protocol

Use the crate's default rule assets, one fresh Hiragana / Direct context per
row, and the exact [synthetic dictionary](../crates/tsugu-input/src/sample.skk)
used by Tsugu. The [key traces](comparisons/skk.tsv) use underscore for Space.
Finish each trace with Return in CSKK or a composition flush in Tsugu. Compare
committed strings verbatim. An unfinished registration therefore matters.
The test does not compare interim marked text, candidate annotations, key
consumption or GUI behavior. A small, hand-selected test is a regression
check, not a population accuracy estimate.

The [standalone adapter](comparisons/cskk.rs) is a separate Rust program.
The measured build used the published CSKK 3.1.4 source archive with SHA-256
`d211d1b8b9f13d2a85950d2dfaf4773caad3dc664de0c32fd081d6a9a746df45`.
The temporary build removed only the unused cargo-c build dependency, since
the package declares no build script and the comparison needs only the Rust
library. No upstream source changes were made. Use a Linux host with
libxkbcommon available to the linker and the Ohm toolchain. The following
replay also works with the original manifest and its build dependencies.
Run from the repository root. Keep the scratch project outside this repository.

```sh
cargo +ohm info cskk@3.1.4
work=$(mktemp -d)
cargo +ohm new --name cskk_compare --bin --vcs none "$work/runner"
cp docs/comparisons/cskk.rs "$work/runner/src/main.rs"
printf 'cskk = "=3.1.4"\n' >> "$work/runner/Cargo.toml"
assets=$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -type d -path '*/cskk-3.1.4/assets' -print -quit)
cargo +ohm run --manifest-path "$work/runner/Cargo.toml" -- \
  docs/comparisons/skk.tsv crates/tsugu-input/src/sample.skk "$assets" > "$work/output.tsv"
cargo +ohm run -p tsugu-input --example compare -- \
  docs/comparisons/skk.tsv "$work/output.tsv"
```

## Observed results

On Linux x86-64, using the same 20 synthetic traces, Tsugu matched all
20 project expectations. CSKK matched 18. The two engines agreed on 18
committed outputs, including both okuri choices and implicit acceptance.
These expectations encode personal preferences, so disagreements do not
imply CSKK defects.

| Trace | Tsugu | CSKK 3.1.4 | Decision |
| --- | --- | --- | --- |
| `konnichiha` | こんにちは | こんいちは | Keep the second n available before a vowel. |
| `/123_` | １２３ | Empty commit | Keep built-in numeric candidates when the dictionary lacks numeric templates. |

Re-run on intentional rule changes. External macSKK and neural
accuracy comparisons remain open. The measurements above apply only to CSKK.

## Additional CSKK dictionary replay

A second run used CSKK's packaged SKK-JISYO.S revision 1.55 (GPL-2.0-or-later),
converted from EUC-JP to UTF-8 for both engines. No dictionary, trace outputs
or derived data are distributed. The [sampler](comparisons/skk_sample.py)
takes every tenth eligible reading of at least two characters in source
order. It requires single-kana reverse mappings from the project romanization
table and uses the dictionary's first surface as the expected value. This
selects a narrow, Tsugu-biased subset. It tests input rules and lookup rather
than real-world candidate preference. All 232 traces produced the expected
first candidate in Tsugu. CSKK matched 228. The four divergent traces used
the `xn` spelling of the syllabic nasal.

Continue with the scratch project from the preceding protocol.

```sh
iconv -f EUC-JP -t UTF-8 "$assets/../tests/data/dictionaries/SKK-JISYO.S" > "$work/small.skk"
python3 docs/comparisons/skk_sample.py "$work/small.skk" > "$work/sample.tsv"
cargo +ohm run --bin tsugu -- compile skk "$work/small.bin" < "$work/small.skk"
cargo +ohm run --manifest-path "$work/runner/Cargo.toml" -- \
  "$work/sample.tsv" "$work/small.skk" "$assets" > "$work/reference.tsv"
cargo +ohm run -p tsugu-input --example compare -- \
  "$work/sample.tsv" "$work/reference.tsv" "$work/small.bin"
```

## Mozc and Akaza

The [sampler](comparisons/mozc_sample.py) takes the first 256 distinct
kana-only readings from successful conversion rows in the Debian
[Mozc 2.29.5160.102 source](https://deb.debian.org/debian/pool/main/m/mozc/mozc_2.29.5160.102+dfsg.orig.tar.xz).
The observed output column contains historical behavior, including multiple
versions and substring-based tests. We compared whole top strings. This
selection favors Mozc and cannot establish general accuracy.

| Engine | Matching historical strings | Matching Tsugu with matrix |
| --- | ---: | ---: |
| Tsugu, word costs only | 6/256 | — |
| Tsugu, word and connection costs | 193/256 | 256/256 |
| Mozc 2.30.5544.102 with UT, WebAssembly | 232/256 | 180/256 |
| Akaza 2026.1229.0 with restricted lexicon | 165/256 | 149/256 |

The Tsugu runs used all ten dictionary shards, 1,334,166 source rows,
and optionally the 2,662 × 2,662 matrix. Use the matrix for normal input.
The [upstream generator](https://github.com/google/mozc/blob/master/src/data_manager/gen_connection_data.py)
orders rows by previous right ID and columns by next left ID, with zero
at the origin. Tsugu stores the original integer costs. These trials
exclude personalization and neural reranking.

The Debian helper failed to open a Mozc session on this host. The
[WebAssembly adapter](comparisons/mozc.mjs) instead ran the
[ibus-web Mozc distribution](https://www.npmjs.com/package/@ibus-web/engine-mozc/v/0.1.0)
in process on Node 24.24. It used one isolated virtual filesystem, a fresh
engine per trace, synthetic roman keys, Space and Enter. All 256 preedit
readings matched the intended kana before conversion. Its UT lexicon
differs from the Debian lexicon. Missing history and configuration warnings
were expected on the empty virtual filesystem.

The [Akaza adapter](comparisons/akaza.rs) ran libakaza with ten paths,
empty history, default reranking, and all three upstream language models.
The full lexicon build was killed under memory pressure. The
[filter](comparisons/akaza_subset.py) preserved dictionary lines keyed
by contiguous substrings of the test readings and the headers (2,034 lines
total). That restriction can affect results. No external dictionaries,
models, converted binaries or observed strings are checked in.

### Replay from the repository root

Use a fresh scratch directory. Review upstream licenses before use.
The example exits with a nonzero status for any difference.

```sh
work=$(mktemp -d)
curl -fsSL 'https://deb.debian.org/debian/pool/main/m/mozc/mozc_2.29.5160.102+dfsg.orig.tar.xz' | tar xJ -C "$work"
source_dir=$(find "$work" -type d -name dictionary_oss -print -quit)
python3 docs/comparisons/mozc_sample.py "$source_dir/evaluation.tsv" > "$work/test.tsv"
for kind in plain matrix; do
  set --
  if [ "$kind" = matrix ]; then set -- "$source_dir/connection_single_column.txt"; fi
  cat "$source_dir"/dictionary??.txt | cargo +ohm run --release --bin tsugu -- compile mozc "$work/$kind.bin" "$@"
done
cut -f1,4 "$work/test.tsv" > "$work/published.tsv"
cargo +ohm run --release -p tsugu-input --example compare -- "$work/test.tsv" "$work/published.tsv" "$work/plain.bin"
```

For [Akaza](https://github.com/akaza-im/akaza/releases/tag/v2026.1229.0),
use the release sources and default model archive. The model SHA-256 in
the measured run was `8a835ddcbb4b9182c31a744b17604a559718e938318b6d17b2dc56ffc768d176`.

```sh
curl -fsSL https://codeload.github.com/akaza-im/akaza/tar.gz/refs/tags/v2026.1229.0 | tar xz -C "$work"
curl -fsSL https://github.com/akaza-im/akaza/releases/download/v2026.1229.0/akaza-default-model.tar.gz | tar xz -C "$work"
mkdir "$work/subset"
ln -s "$work"/akaza-default-model/*.model "$work/subset/"
python3 docs/comparisons/akaza_subset.py "$work/test.tsv" "$work/akaza-default-model/SKK-JISYO.akaza" > "$work/subset/SKK-JISYO.akaza"
cargo +ohm new --name akaza_reference --bin --vcs none "$work/runner"
cp docs/comparisons/akaza.rs "$work/runner/src/main.rs"
printf 'libakaza = { path = "../akaza-2026.1229.0/libakaza" }\n' >> "$work/runner/Cargo.toml"
cargo +ohm run -j1 --manifest-path "$work/runner/Cargo.toml" -- "$work/subset" "$work/test.tsv" > "$work/akaza.tsv"
cargo +ohm run --release -p tsugu-input --example compare -- "$work/test.tsv" "$work/akaza.tsv" "$work/matrix.bin"
```

For Mozc, use a separate Node directory and the published runtime files.

```sh
mkdir "$work/wasm"
cp docs/comparisons/mozc.mjs "$work/wasm/"
python3 docs/comparisons/mozc_keys.py "$work/test.tsv" > "$work/wasm/keys.tsv"
(
  cd "$work/wasm" || exit
  printf '{"type":"module"}\n' > package.json
  npm install --ignore-scripts @ibus-web/runtime@0.1.0 @ibus-web/protocol@0.1.0 effect@4.2.2
  npm pack --ignore-scripts @ibus-web/engine-mozc@0.1.0
  tar xzf ibus-web-engine-mozc-0.1.0.tgz
  cp node_modules/@ibus-web/runtime/dist/ibus-runtime.* .
  cp ibus-runtime.js ibus-runtime.mjs
  mkdir data
  for file in package/dist/data/*.br; do
    node -e 'process.stdout.write(require("node:zlib").brotliDecompressSync(require("node:fs").readFileSync(process.argv[1])))' "$file" | tar xf - -C data
  done
  node mozc.mjs keys.tsv > predictions.tsv
  cut -f1,2 predictions.tsv > ../mozc.tsv
)
paste "$work/test.tsv" "$work/wasm/predictions.tsv" | awk -F '\t' '$3!=$7 {bad++} END {print bad+0}'
cargo +ohm run --release -p tsugu-input --example compare -- "$work/test.tsv" "$work/mozc.tsv" "$work/matrix.bin"
```

### Exact conversion expectations

The historical output column above measures agreement with an earlier
system. The [regression comparison](../tests/mozc_regression.py) reads the
requested strings directly from the pinned Mozc archive. It takes the
first plain `Conversion Expected` row for each kana-only reading in
`oss.tsv` followed by `regression.tsv`. It excludes substring rules,
negative checks, suggestions and expectations with an explicit rank.
The same script reports substring assertions separately. It uses the first
committed string and the first dictionary choice for each of 81 readings,
following the inclusion and exclusion rules in Mozc's
`src/converter/quality_regression_util.cc`. Several readings have more than
one assertion. On the pinned Linux matrix at `c35c7f5`, both paths included
37 of 46 required substrings and avoided 35 of 38 prohibited substrings.
The two gains since `fe8b4f9` came from 手を振った and 5年半の.
Exact matches remained at 99/155 with 144 references in the first eight. Empty or
missing output is an error. These checks do not contribute to the 155
exact cases or measure how often users select lower-ranked alternatives.

Run from the repository root after building the release CLI and daemon.

```sh
python3 -B tests/mozc_regression.py "$source_dir/.." "$work/matrix.bin"
```

With the public matrix on Linux at the conversion code in `5d04d67`,
the CLI commits and dictionary first choices both matched 96/155.
The dictionary included 144 references in the first eight. The 130
readings already in the historical comparison or the 36 and 24 local
fixtures accounted for 95 first choices and 120 matches within eight.
The other 25 had one first choice and 24 matches within eight. That
subset excludes successful historical rows by construction, so it is
biased toward difficult cases. These are regression examples from the
dictionary provider, not an independent estimate of everyday accuracy.

A follow-up on the same 155 cases changed two first choices and no other
top-eight lists. After an object particle, a positive-cost noun can span a
verb stem plus たい or そう with a copula. When the dictionary also contains
the stem, its matching plain godan verb and the auxiliary, Tsugu reduces
the stem cost to one third. Extending the sentence rechecks that condition.
This raised the dictionary first-choice count from 96 to 98 and the
additional subset from one to three. Both examples were known during
development. All 60 previous local cases kept their top-eight lists.
