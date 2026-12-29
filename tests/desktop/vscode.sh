#!/bin/bash
set -euo pipefail
[[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "${RUNNER_OS:-}" == macOS && "${GITHUB_ACTIONS:-}" == true ]] || exit 1
app="/Applications/Visual Studio Code.app"
bundle=com.microsoft.VSCode
cask=visual-studio-code
if [[ "${1:-}" == --cursor ]]; then
  app="/Applications/Cursor.app"
  bundle=com.todesktop.230313mzl4w4u92
  cask=cursor
fi
if ! test -d "$app"; then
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
python3 tests/desktop/editor.py "$editor" "$@"
