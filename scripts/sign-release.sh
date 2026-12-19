#!/usr/bin/env bash
set -euo pipefail

# Sign the module tree exactly as a git install will see it.
#
# `orqella module sign` digests every file in the working tree that is not a
# known runtime path, including gitignored build output such as backend/bin/.
# Signing the checkout directly can therefore produce a signature that no
# clean clone can reproduce. This script exports HEAD with `git archive`,
# signs that tree, and copies the signature back for the follow-up commit.

cd "$(dirname "$0")/.."

if ! command -v orqella >/dev/null 2>&1; then
  printf 'orqella CLI not found\n' >&2
  exit 1
fi

if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  printf 'working tree has uncommitted changes; commit them before signing\n' >&2
  exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git archive HEAD | tar -x -C "$work"
(
  cd "$work"
  orqella module sign .
)
digest="$(python3 - "$work/ORQELLA_SIGNATURE.json" <<'EOF'
import json
import sys
with open(sys.argv[1]) as source:
    signature = json.load(source)
if signature["schema"] != 2 or signature["algorithm"] != "ml-dsa-65":
    sys.exit("Use an ML-DSA-65 capable Orqella CLI to sign new releases")
print(signature["digest"], signature["fingerprint"])
EOF
)"
cp "$work/ORQELLA_SIGNATURE.json" ORQELLA_SIGNATURE.json
printf 'signed HEAD (%s)\n' "$digest"
printf 'commit ORQELLA_SIGNATURE.json to publish this signature\n'
