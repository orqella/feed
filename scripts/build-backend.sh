#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo build --release --manifest-path backend/Cargo.toml

mkdir -p backend/bin
cp backend/target/release/feed-server backend/bin/feed-server
chmod +x backend/bin/feed-server

printf 'built %s\n' "$(pwd)/backend/bin/feed-server"
