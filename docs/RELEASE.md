# Release

This is the release checklist for Feed. The Rust sidecar is a single binary;
the page is static files, so packaging is mostly building and signing the
artifact matrix.

## Build

```bash
./scripts/check.sh
./scripts/package-release.sh
```

`package-release.sh` builds the current host target and prints a ready-to-paste
`[[backend.artifacts]]` entry with the SHA-256. The release workflow in
`.github/workflows/release.yml` builds and uploads:

| Platform | Runner | Artifact |
| --- | --- | --- |
| linux-x86_64 | ubuntu-latest | `feed-server-linux-x86_64` |
| linux-aarch64 | ubuntu-24.04-arm | `feed-server-linux-aarch64` |
| macos-x86_64 | macos-15-intel | `feed-server-macos-x86_64` |
| macos-aarch64 | macos-15 | `feed-server-macos-aarch64` |
| windows-x86_64 | windows-latest | `feed-server-windows-x86_64.exe` |

Run the workflow manually from the Actions tab (`gh workflow run release.yml`)
when a release is wanted. It also runs fmt, clippy, and tests.

## Manifest

Add one artifact per platform to `module.toml`:

```toml
[[backend.artifacts]]
platform = "linux-x86_64"
url = "https://github.com/orqella/feed/releases/download/v0.23.0/feed-server-linux-x86_64"
sha256 = "..."
```

Use the exact digest from the artifact's `.sha256` file. Keep the commented
template only if the manifest has no released artifacts yet.

## Sign and publish

Use an ML-DSA-65 capable Orqella CLI. The release script requires signature
schema 2. Verify the new `ml-dsa-65:` fingerprint independently before
publishing, and upgrade receivers before switching the publisher. Existing
Ed25519 trust does not carry over. Commit all release files first, then sign
the committed tree:

```bash
# Exports HEAD, signs it, and copies the signature back. Running `module sign`
# in the working tree directly can include gitignored backend/bin/ output and
# produce a signature that a clean clone cannot reproduce.
./scripts/sign-release.sh
git add ORQELLA_SIGNATURE.json
git commit -m "Sign Feed 0.23.0"

# Print the public key/fingerprint for trust instructions.
orqella module key

# Create an installable package for a local clean-machine test.
orqella module export feed dist/feed.orqella
```

Publish the five binaries and checksums under the matching git tag, then add
the module index entry. A consumer trusts the publisher key once in Settings;
future updates are verified against it.

Note: `orqella module export` currently normalizes executable file modes while
packaging. If `orqella module verify` rejects a locally exported package after
a successful `module sign`, verify the release artifact copies or report the
export/verify mode mismatch upstream; the signed source tree remains valid.

## Clean-machine test

On a machine with no Rust, Python, or system SQLite:

```bash
orqella module import dist/feed.orqella
orqella module install feed
```

Approve `backend` and `storage`, add one source, refresh it, and restart the
daemon. The sidecar should start from the bundled binary and create
`data/feed.db`. Do the same manual start check on macOS and Windows; code
signing/notarization is outside this module's scope.

## Upgrade test

Keep a copy of an older `data/feed.db`, start a new sidecar against it, and
confirm:

- migrations advance `schema_version`
- sources, items, read/saved/hidden state, channels, interactions, and learned
  weights survive
- FTS search still works

## Backup and restore

Create a backup from **Sources → Maintenance → Create backup** (the 20 newest
are kept), or:

```bash
sqlite3 data/feed.db "VACUUM INTO 'data/backups/manual.db'"
```

To restore: stop the module, replace `data/feed.db` with the backup, remove
stale `-wal`/`-shm` files, and start the module. WAL is checkpointed during a
backup.
