#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml

if command -v node >/dev/null 2>&1; then
  node --check ui/app.js
  node --check ui/pipeline-editor-core.js
  node --check ui/source-editor.js
  node --test ui/pipeline-editor.test.mjs
else
  printf 'node not found; skipped UI unit tests\n'
fi

if command -v orqella >/dev/null 2>&1; then
  orqella module check .
else
  printf 'orqella CLI not found; skipped module check\n'
fi
