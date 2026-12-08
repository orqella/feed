# Feed

A local-first feed reader and personal recommender for Orqella.

Feed pulls public content from free, legitimate APIs and feeds, keeps it in a
single local SQLite file, and ranks it for one person. It is an Orqella module:
the daemon manages its lifecycle and the page is served in the normal module
iframe. There is no Feed account, cloud service, or telemetry.

> **Status: v0.8.5.** Hacker News, Lobsters, generic RSS/Atom, Civitai,
> Bluesky, Mastodon, Lemmy, PieFed, arXiv, Hugging Face, Steam, YouTube, and
> GitHub, and declarative custom JSON APIs ingest into a local SQLite store.
> The page has a list/reader, source management, OPML/JSON import/export,
> search, save/read/hide state, a resizable reader pane, thumbnails, and a
> working overview card. **Channels** add
> built-in and user-defined views with source membership, labels, tags,
> keywords, authors, domains, languages, media, and max-age filters, plus live
> preview counts. **For You is ranked locally** with explainable determinism,
> diversity caps, exploration, a "Why this?" view, and an online logistic layer
> that learns from saves, hides, more/less-like, and dwell. The offline replay
> harness is built in. **Reader mode**, JSON/OPML import-export, SQLite backups,
> maintenance controls, and a release workflow are in place. Embeddings remain
> optional and later. Thumbnails and article images are fetched by the
> sidecar through the SSRF-safe client and a local cache, so the browser never
> contacts image hosts. The plan is in
> [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md).

| Module fact | Value |
| --- | --- |
| ID | `feed` |
| Scope | `hub` — one ingestion point and one personal reading history |
| Permissions | `backend`, `storage` |
| Runtime | Rust sidecar, axum on `127.0.0.1:$ORQELLA_MODULE_PORT` |
| Store | `data/feed.db`, SQLite WAL + FTS5, bundled into the binary |
| Ranking | Local, explainable; no account or remote model |

## Why this shape

- **Rust sidecar.** Ingestion is long-running, concurrent, and data-heavy.
  A single Rust binary avoids a Python virtualenv and gives predictable
  resource use.
- **SQLite, bundled into the binary.** One portable file under `data/`, with
  WAL, transactions, FTS5 search, and no external database service. The module
  is still a module: copy the directory (or restore an Orqella backup) and the
  data comes with it.
- **Anonymous-first.** The useful public surfaces of Hacker News, Lobsters,
  Civitai, RSS, Bluesky, Mastodon, Lemmy, PieFed, arXiv, Hugging Face, Steam,
  YouTube, and GitHub are readable without an account. Authenticated timelines
  are a later option, not a prerequisite.
- **Local recommendations.** An explainable, online linear ranker learns from
  opens, dwell, saves, and hides. Keyword/tag features come first; optional
  local embeddings are a later, separately packaged feature. The installed
  ranker ships deterministic explanations plus a local online layer; optional
  embeddings are not required for a useful feed.

## Sources

| Source | Public access | Notes |
| --- | --- | --- |
| Hacker News | Firebase + Algolia | Top/new/best/front page and search |
| Lobsters | JSON + RSS | Hottest/newest/tag feeds |
| RSS / Atom / JSON Feed | Any feed URL | OPML import/export; the universal feed fallback |
| Custom JSON API | Any public JSON endpoint | Declarative field mapping; add API sources without a rebuild |
| Bluesky | Public AppView | Custom feeds and author feeds; search needs auth |
| Mastodon | Public + tag timelines | Instance may restrict anonymous previews |
| Lemmy | API v3 | Community and instance listings; v3 compat in Lemmy 1.0 |
| PieFed | `/api/alpha` | Separate adapter from Lemmy |
| Steam News | `ISteamNews/GetNewsForApp` | Add app IDs; no key |
| Civitai | Site API v1 | Trending models; `civitai.com` or `civitai.red`; NSFW off by default |
| arXiv | Atom API | 3-second delay, once-per-day queries |
| Hugging Face | Hub API | Trending models/datasets/spaces and daily papers |
| YouTube | Channel RSS | Resolve a handle once, then poll the feed |
| GitHub | Releases/tags/commits Atom | Public repositories only |

The detailed endpoint, auth, quota, and caveat table is
[`docs/SOURCES.md`](docs/SOURCES.md). For public JSON APIs, see
[`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md) for the declarative mapping
format. Release steps, signing, and the artifact
matrix are in [`docs/RELEASE.md`](docs/RELEASE.md).

## Channels

A channel is a saved view, not a folder. The built-ins are:

- **For You** — every enabled source, ranked locally with a 14-day window
- **Today** — the last 24 hours, ranked locally
- **All** — every enabled source, chronological
- **Saved** — items you saved, independent of source health

Right-click a source on desktop or long-press it on mobile to refresh just
that source. Hidden items are removed from every channel and can be restored
from **Sources → Hidden items**. A source can also be hidden as a whole from
its editor; its sidebar row is hidden by default and all of its items stay
excluded everywhere. Use **Show hidden sources** in the Hidden items section
to reveal the rows. **Duplicate** on a source row opens the add form prefilled
from that source. **Mark all read** applies the active channel,
source, or search filter. The auto-read delay is configurable (default 5s;
0 disables it).

User channels add source membership (or explicitly all enabled sources) and any
combination of labels, include or exclude tags/keywords, authors, domains,
languages, media-only, and max age. Deleting every selected source leaves the
channel empty rather than silently expanding it to every source.
The editor shows a live preview count before saving. Channel unread counts are
cached for 30 seconds. The same item can appear in several channels; read,
saved, and hidden state is global. Hiding is a reversible removal, not
deletion: the item stays stored with its read/saved state, disappears from
every channel, and can be restored from **Sources → Hidden items** or the
brief Undo toast. Hiding also contributes a negative ranking signal.

### Ranking and online learning

For You and channels with the **Recommended** sort use a local score:
freshness (per source kind), engagement, channel fit, source/kind/tag/author/
domain affinity, and seen/read penalties. The first 100 positions are
diversified (2/source, 2/author, 3/domain per 20) with one exploration slot per
20. The reader explains the top contributions under **Why this?**.

A local logistic layer learns a weight for each item feature — source, kind,
tag, author, domain, language, and whether media is present — from saves,
hides, more/less-like, and decisive dwell. It also keeps a decaying affinity
snapshot from opens and dwell. Influence ramps to full over 50 learned
interactions, weights decay with a 180-day half-life, and
**Sources → Reset learned ranking** clears the weights and interaction history.
The model is stored in the same SQLite file; no data leaves the machine and
there is no text model or embedding involved.

Run the offline replay against the module database:

```bash
FEED_DATA_DIR=~/.local/share/orqella/modules/feed/data \
  backend/bin/feed-server eval

# machine-readable
FEED_DATA_DIR=... backend/bin/feed-server eval --json
```

The replay compares chronological, engagement, and learned ranking on a
time-based train/test split and reports P@10, R@50, NDCG@20, AUC, diversity,
and coverage.

### Reader mode

**Reader mode** is an opt-in button in the reader. It fetches the original
article through the same SSRF-safe client (2 MB cap), strips page chrome,
prefers `<article>`/`<main>`, and sanitizes the result with the same allow-list
as feed bodies. Fetching the page reveals your IP to that site; the UI says so.
There is no PDF/browser automation and no storage of the fetched article.

### Backup and restore

**Sources → Maintenance → Create backup** runs SQLite `VACUUM INTO` and writes a
consistent file under `data/backups/` (the 20 newest are kept). The module can
also prune expired items
from the same panel; retention is controlled by the module config. To restore,
stop the module, replace `data/feed.db` with the backup, and start it again.
Sources, reading state, channels, interactions, and learned weights all travel
with the file.

## Suggested starter pack

A balanced first run:

| Name | Kind | Why |
| --- | --- | --- |
| Hacker News · Top | `hackernews` | Broad tech news |
| Lobsters · Hottest | `lobsters` | Programming/community signal |
| Civitai · Trending | `civitai` | AI model releases, SFW by default |
| Bluesky · Science | `bluesky` | Public science feed without an account |
| Mastodon · #rust | `mastodon` | Federated hashtag conversation |
| Lemmy · technology | `lemmy` | Community link aggregation |
| PieFed · technology | `piefed` | PieFed's own API and ranking |
| arXiv · cs.CL | `arxiv` | Native arXiv query and Atom metadata |
| Hugging Face · Daily Papers | `huggingface` | Curated AI papers with discussion |
| Steam · Team Fortress 2 | `steam` | Game news and updates |
| YouTube · Fireship | `youtube` | Channel videos via the public feed |
| GitHub · rust-lang/rust | `github` | Releases, tags, or commits |
| Rust Blog | `rss` | Project news |
| Simon Willison | `rss` | AI/LLM tooling |
| Phoronix | `rss` | Linux and hardware |
| Ars Technica | `rss` | General tech reporting |
| LWN Headlines | `rss` | Linux news |

These are examples, not defaults. Each can be paused or removed in
**Sources**; nothing is created on a fresh install until the user adds it.

## Architecture

```text
Orqella shell
  └── module page (sandboxed iframe)
        └── window.orqella.call("backend.request", ...)
              └── feed-server (Rust, 127.0.0.1:<allocated port>)
                    ├── axum HTTP API, token-authenticated
                    ├── scheduler + per-source adapters
                    ├── safe HTTP client (timeouts, size caps, SSRF checks)
                    ├── SQLite: data/feed.db (WAL, FTS5)
                    └── ranker: transparent features + online updates
```

The daemon starts the sidecar in the module directory and sets
`ORQELLA_MODULE_PORT`, `ORQELLA_MODULE_TOKEN`, `ORQELLA_MODULE_CONFIG`, and
`HOME=<module>/data/home`. Runtime data lives in `data/`; it is ignored by git.

## First run in five minutes

1. Open **Feed** from the Orqella app launcher.
2. Click **Sources → Add source**, pick a kind, and use a preset or fill the
   form. **Test** fetches one page without saving.
3. Switch between **For You**, **All**, **Saved**, or a custom channel.
4. Open an item; **Reader mode** extracts the original article, and **Why
   this?** explains the ranking.
5. Save/hide/more/less or dwell to start local learning. Reset it from
   **Sources**.

Nothing is fetched until you add a source. The page works with the sidecar
stopped and shows a clear recovery card.

## Development

```bash
# Build the Rust sidecar into backend/bin/feed-server
./scripts/build-backend.sh

# Build a release binary + SHA-256 and print a manifest artifact entry
./scripts/package-release.sh

# Run a disposable dev sidecar from a copy of the live database
./scripts/dev-server.sh --refresh

# Offline ranking replay against the module database
FEED_DATA_DIR=data backend/bin/feed-server eval

# Validate the module manifest and files
orqella module check .

# Install/update the local module and open it
orqella module dev .
```

`backend/bin/` and `backend/target/` are ignored. A direct git install needs
the release artifacts declared in `module.toml`; local development uses the
built binary fallback.

Backend checks:

```bash
cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml
```

## Data and privacy

- `data/feed.db` contains sources, items, reading state, and learned interest
  weights. It is not encrypted; use full-disk encryption if the reading history
  matters. The sidecar never reads the shell cookie or the sidecar token of any
  other module.
- All outbound requests go through one client with timeouts, response size
  caps, redirect checks, and private-address rejection. That includes
  thumbnails and inline article images: they are fetched by the sidecar and
  served through a same-origin module capability, not loaded by the browser.
- The sidecar opts out of the default filesystem sandbox because the bwrap
  profile cannot reach systemd-resolved's `/run/systemd/resolve`. Linux uses
  bubblewrap, macOS uses sandbox-exec, and Windows currently has no filesystem
  isolation; enabling the sandbox would therefore not behave identically
  across platforms. The sidecar only reads its module directory and network.
  Other first-party modules make the same tradeoff.
- Feed HTML and Markdown are rendered to sanitized HTML before they reach the
  iframe. Reader mode uses the same allow-list and never stores the fetched
  article.
- Remote images are off by default. When enabled, the sidecar fetches them
  through the safe client and a bounded local cache; the image host still sees
  your machine's IP, but the browser never contacts it. The separate "Show
  feed thumbnails" setting only works when remote images are enabled. Known
  sensitive-media items show blurred thumbnails that reveal on click; textual
  content warnings still gate the body. Links always open the original page.
- No analytics, crash reporting, or recommendation service is contacted. The
  only network traffic is the sources you configure.

## Documentation

- [`docs/DESIGN.md`](docs/DESIGN.md) — architecture, data model, ingestion,
  ranking, API, UI, security, portability, and open questions.
- [`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md) — add a public JSON API
  source by configuration.
- [`docs/SOURCES.md`](docs/SOURCES.md) — per-source API notes and caveats.
- [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) — milestones,
  tasks, acceptance criteria, risks, and release packaging.
- [`docs/RELEASE.md`](docs/RELEASE.md) — artifact matrix, signing, clean-machine
  install, and backup/restore steps.
- [`CHANGELOG.md`](CHANGELOG.md) — release history.
- [`AGENTS.md`](AGENTS.md) — conventions for agents editing this repository.

## License

MIT. See [`LICENSE`](LICENSE).
