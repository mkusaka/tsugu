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
python3 tests/dictionary_allocations.py --matrix "$work/matrix.bin"
