#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' module.toml | head -1)"
target="$(rustc -vV | sed -n 's/^host: //p')"
case "$target" in
  x86_64-unknown-linux-gnu) platform="linux-x86_64" ;;
  aarch64-unknown-linux-gnu) platform="linux-aarch64" ;;
  x86_64-apple-darwin) platform="macos-x86_64" ;;
  aarch64-apple-darwin) platform="macos-aarch64" ;;
  x86_64-pc-windows-msvc) platform="windows-x86_64" ;;
  *) platform="$target" ;;
esac

binary="backend/target/release/feed-server"
artifact="feed-server-$platform"
[ -f "${binary}.exe" ] && binary="${binary}.exe" && artifact="${artifact}.exe"

cargo build --manifest-path backend/Cargo.toml --release
mkdir -p dist
cp "$binary" "dist/$artifact"
(
  cd dist
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$artifact" > "$artifact.sha256"
  else
    shasum -a 256 "$artifact" > "$artifact.sha256"
  fi
)
digest="$(awk '{print $1}' "dist/$artifact.sha256")"
base="${RELEASE_BASE_URL:-https://github.com/orqella/feed/releases/download/v$version}"

cat <<EOF
Built dist/$artifact

Add this to module.toml before publishing:

[[backend.artifacts]]
platform = "$platform"
url = "$base/$artifact"
sha256 = "$digest"

After committing the artifact hashes, run scripts/sign-release.sh with
an ML-DSA-65 capable Orqella CLI and commit ORQELLA_SIGNATURE.json.
EOF
