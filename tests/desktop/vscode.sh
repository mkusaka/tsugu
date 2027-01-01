#!/bin/bash
set -euo pipefail
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "${RUNNER_OS:-}" == macOS && "${GITHUB_ACTIONS:-}" == true ]] || exit 1
app="/Applications/Visual Studio Code.app"
bundle=com.microsoft.VSCode
cask=visual-studio-code
if [[ "${1:-}" == --cursor ]]; then
  # Resolve the requested Cursor release explicitly. A moving cask alias
  # can install an editor under a different brand and application name.
  [[ $(uname -m) == arm64 ]]
  work=$(mktemp -d)
  trap 'rm -rf -- "$work"' EXIT
  # The provider and IME trials run in the same disposable job. Share
  # only the pinned archive. Extract and verify a fresh app each time.
  digest=e3d3202fb6f27e8475b5e9a7f6510f75308eaa47fe8551484edf256aaf1fcb2e
  archive="${RUNNER_TEMP:?}/tsugu-cursor-$digest.zip"
  [[ ! -L "$archive" ]]
  if [[ ! -e "$archive" ]]; then
    curl -fsSL --retry 2 --max-time 150 \
      'https://downloads.cursor.com/production/c6285feaba0ad62603f7c22e72f0a170dc8415a5/darwin/arm64/Cursor-darwin-arm64.zip' -o "$work/editor.zip"
    [[ $(shasum -a 256 "$work/editor.zip" | cut -d ' ' -f1) == "$digest" ]]
    mv "$work/editor.zip" "$archive"
  fi
  [[ -f "$archive" && ! -L "$archive" ]]
  [[ $(shasum -a 256 "$archive" | cut -d ' ' -f1) == "$digest" ]]
  ditto -x -k "$archive" "$work"
  app="$work/Cursor.app"
  codesign --verify --deep --strict "$app" 2>/dev/null || { echo 'Cursor signature verification failed'; exit 1; }
  echo 'Testing pinned Cursor 2.6.22'
  bundle=com.todesktop.230313mzl4w4u92
elif ! test -d "$app"; then
  HOMEBREW_NO_AUTO_UPDATE=1 brew install --cask "$cask" >/dev/null 2>&1 || {
    echo "$cask installation failed"
    exit 1
  }
fi
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleIdentifier raw -o - "$plist")" = "$bundle"
executable=$(plutil -extract CFBundleExecutable raw -o - "$plist")
editor="$app/Contents/MacOS/$executable"
test -x "$editor"
# An IME run uses a separate observer extension and no completion provider.
# Resolve and verify the pinned editor before selecting any input source.
if [[ "${1:-}" == --ime || ( "${1:-}" == --cursor && "${2:-}" == --ime ) ]]; then
  args=(python3 tests/desktop/editor_ime.py)
  if [[ "$1" == --cursor ]]; then
    args+=(--cursor "$app")
    shift
  fi
  shift
  if [[ "$#" == 1 && "${1:-}" == --probe ]]; then
    "${args[@]}" --probe
  elif [[ "$#" == 0 ]]; then
    target/debug/examples/select_source --run "${args[@]}"
  else
    echo 'Expected [--cursor] --ime [--probe]' >&2
    exit 1
  fi
else
  python3 tests/desktop/editor.py "$editor" "$@"
fi
