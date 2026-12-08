#!/usr/bin/env bash
# Run a second Feed sidecar against a disposable copy of the live database.
# The live module is never touched. Scheduler and maintenance are disabled so
# smoke tests do not fetch upstream sources.
set -euo pipefail

cd "$(dirname "$0")/.."

LIVE_DIR="${FEED_LIVE_DATA:-$HOME/.local/share/orqella/modules/feed/data}"
DEV_DIR="${FEED_DEV_DATA:-/tmp/opencode/feed-dev}"
PORT="${FEED_DEV_PORT:-34570}"
TOKEN="${FEED_DEV_TOKEN:-feed-dev-token-0123456789}"
REFRESH=0

for arg in "$@"; do
  case "$arg" in
    --refresh) REFRESH=1 ;;
    *) printf 'usage: %s [--refresh]\n' "$0" >&2; exit 2 ;;
  esac
done

if [[ ! -x backend/bin/feed-server ]]; then
  printf 'backend/bin/feed-server is missing; run ./scripts/build-backend.sh first\n' >&2
  exit 1
fi

mkdir -p "$DEV_DIR/home"

if [[ "$REFRESH" == "1" || ! -f "$DEV_DIR/feed.db" ]]; then
  if [[ ! -f "$LIVE_DIR/feed.db" ]]; then
    printf 'live database not found at %s/feed.db\n' "$LIVE_DIR" >&2
    exit 1
  fi
  rm -f "$DEV_DIR/feed.db" "$DEV_DIR/feed.db-wal" "$DEV_DIR/feed.db-shm"
  if command -v sqlite3 >/dev/null 2>&1; then
    sqlite3 "$LIVE_DIR/feed.db" ".backup '$DEV_DIR/feed.db'"
  else
    cp "$LIVE_DIR/feed.db" "$DEV_DIR/feed.db"
  fi
  printf 'copied live database to %s/feed.db\n' "$DEV_DIR"
else
  printf 'reusing dev database at %s/feed.db (pass --refresh to recopy)\n' "$DEV_DIR"
fi

export FEED_DATA_DIR="$DEV_DIR"
export FEED_DISABLE_SCHEDULER=1
export HOME="$DEV_DIR/home"
export ORQELLA_MODULE_PORT="$PORT"
export ORQELLA_MODULE_TOKEN="$TOKEN"
export ORQELLA_MODULE_CONFIG="${FEED_DEV_CONFIG:-{\"default_refresh_minutes\":60,\"retention_days\":30,\"recommendations\":true,\"load_remote_images\":true,\"show_thumbnails\":true,\"auto_read_seconds\":5,\"log_level\":\"debug\"}}"

printf 'dev Feed: http://127.0.0.1:%s/health (token: %s)\n' "$PORT" "$TOKEN"
exec backend/bin/feed-server
