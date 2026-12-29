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

Re-run on intentional rule changes. External Mozc, Akaza, macSKK and neural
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
