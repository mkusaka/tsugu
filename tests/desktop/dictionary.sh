#!/bin/bash
# Download the public benchmark input only in disposable CI. Nothing is uploaded.
set -euo pipefail
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "${RUNNER_OS:-}" == macOS && "${GITHUB_ACTIONS:-}" == true ]]
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
curl -fsSL --retry 2 --max-time 180 \
  'https://deb.debian.org/debian/pool/main/m/mozc/mozc_2.29.5160.102+dfsg.orig.tar.xz' -o "$work/source.tar.xz"
verify() {
  [[ $(shasum -a 256 "$1" | cut -d ' ' -f1) == "$2" ]] || {
    echo "Unexpected public dictionary digest"
    exit 1
  }
}
verify "$work/source.tar.xz" 267432a38286dfcf04614a4874c38a723c1cfe85d3bfc64e27a83efadc0b184f
tar -xf "$work/source.tar.xz" -C "$work"
src=$(find "$work" -type d -name dictionary_oss -print)
[[ -d "$src" ]]
export LC_ALL=C
cat "$src"/dictionary??.txt | target/release/tsugu compile mozc "$work/matrix.bin" "$src/connection_single_column.txt"
verify "$work/matrix.bin" f8436e75eadf6e39be3b5c46db180c36ff376c0ec38c987f55b149b4e90aa493
python3 tests/real_dictionary.py --profile --matrix "$work/matrix.bin"
python3 tests/real_dictionary.py --gate --matrix "$work/matrix.bin"
python3 tests/real_dictionary.py --extended --gate --matrix "$work/matrix.bin"
python3 -B -X utf8 tests/mozc_regression.py "$src/.." "$work/matrix.bin"
python3 tests/dictionary_allocations.py --matrix "$work/matrix.bin"

cargo build --quiet --locked --release -p tsugu-input --example dictionary_edits --example clauses --example reconversion --example corrections --example selection_replay
target/release/examples/clauses "$work/matrix.bin"
target/release/examples/corrections "$work/matrix.bin"
target/release/examples/reconversion "$work/matrix.bin" --check-fallback
# Reuse evaluation.tsv from the verified archive. Keep the selected pairs
# in the pipe and print only the aggregate comparison.
python3 -X utf8 docs/comparisons/mozc_sample.py "$src/evaluation.tsv" | cut -f3,4 |
  target/release/examples/reconversion "$work/matrix.bin" --pairs |
  awk '/^pairs=256 readings=[0-9]+ first=[0-9]+$/ {print; count++}
       END {if (count != 1) exit 1}'
# Three independent processes, each after eight warmup traces.
for run in 1 2 3; do
  # Keep all three process samples. CI scheduling affects the latency,
  # so validate the coverage and report misses separately from correctness.
  target/release/examples/reconversion "$work/matrix.bin" --long |
    awk -v run="$run" '
      BEGIN {
        size["reconvert"]=size["first_right"]=size["extend"]=120
        size["convert16"]=size["segments"]=120
        size["next_right"]=size["alternating"]=1200
        size["reading"]=1320
      }
      /^open [0-9]+ us$/ { next }
      NF != 4 || !($1 in size) || $2 != "n=" size[$1] ||
        $3 !~ /^p50_ns=[0-9]+$/ || $4 !~ /^p95_ns=[0-9]+$/ { exit 1 }
      {
        if (++count[$1] != 1 || substr($3,8)+0 > substr($4,8)+0) exit 1
        print "long_reconversion", "run=" run, "workload=" $1, $2, $3, $4
        if ($1 == "reconvert" && substr($4,8)+0 >= 5000000)
          print "long_reconversion", "run=" run, "p95_target_missed=1"
      }
      END { for (key in size) if (count[key] != 1) exit 1 }
    '
  target/release/examples/dictionary_edits "$work/matrix.bin" |
    awk -v run="$run" '
      /^(space n=100|respace n=300) p95_ns=[0-9]+ p99_ns=[0-9]+$/ {
        label = ($1 == "space" ? "initial_space" : "edited_space")
        count[label]++
        print "dictionary_edits", "run=" run, "workload=" label, $2, $3, $4
      }
      END { if (count["initial_space"] != 1 || count["edited_space"] != 1) exit 1 }
    '
done

# Spread the short push trial across the file, keeping every long input.
# A manually dispatched model run exercises the entire corpus.
awk -v full="${GITHUB_EVENT_NAME:-}" '
  full == "workflow_dispatch" || NR % 64 == 1 || length($0) > 512
' "$src/../test/stress_test/sentences.txt" |
  target/release/examples/selection_replay "$work/matrix.bin" |
  awk -v full="${GITHUB_EVENT_NAME:-}" '
    /^rows=[1-9][0-9]* alternatives=[1-9][0-9]* over_512_bytes=61 partial=[1-9][0-9]*$/ {
      if (full == "workflow_dispatch" && $1 != "rows=9055") exit 1
      print
      count++
    }
    END { if (count != 1) exit 1 }
  '
