#!/bin/bash
set -euo pipefail
if [[ "${GITHUB_ACTIONS:-}" != true || "${RUNNER_ENVIRONMENT:-}" != github-hosted || "${RUNNER_OS:-}" != macOS || "$(uname -s)" != Darwin ]]; then
    echo 'TextEdit UI tests require a disposable GitHub-hosted macOS runner.' >&2
    exit 1
fi
exec python3 "$(dirname "$0")/runner.py" "$@" 2>&1
