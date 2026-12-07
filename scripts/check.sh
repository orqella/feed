#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml

if command -v orqella >/dev/null 2>&1; then
  orqella module check .
else
  printf 'orqella CLI not found; skipped module check\n'
fi
