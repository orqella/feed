# Feed — design

Status: v0.30.0. M1 (link feeds, RSS/Atom, gallery support, reader, source
management), M2/M3 (Bluesky, Mastodon, Lemmy, PieFed, arXiv, Hugging Face,
Steam, YouTube, GitHub), M4 (channels, deterministic ranking, online learning,
replay), and M5 product/release polish (reader mode, JSON import, backups,
accessibility, release workflow) are implemented. Optional local semantic
embeddings are implemented behind a setting; hosted signed artifacts remain an
external follow-up. The implementation plan is
in
[`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) and the source setup guide is
in [`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md).

## Contents

1. [Summary](#1-summary)
2. [Goals and non-goals](#2-goals-and-non-goals)
3. [Product model](#3-product-model)
4. [Architecture](#4-architecture)
5. [Storage](#5-storage)
6. [Ingestion](#6-ingestion)
7. [Pipeline templates](#7-pipeline-templates)
8. [Ranking](#8-ranking)
9. [HTTP API](#9-http-api)
10. [UI](#10-ui)
11. [Security and privacy](#11-security-and-privacy)
12. [Portability and operations](#12-portability-and-operations)
13. [Failure modes](#13-failure-modes)
14. [Decisions and alternatives](#14-decisions-and-alternatives)
15. [Open questions](#15-open-questions)
16. [References](#16-references)

## 1. Summary

Feed is a personal, local-first reader for public content. It ingests from
free, documented APIs and feeds, normalizes everything into one item model,
stores it in a single SQLite file, and presents a reader plus an explainable
recommendation view. It is an Orqella module with a Rust sidecar; there is no
Feed server, account, or cloud dependency.

The product has three layers:

1. **Sources** — one configured endpoint each (an HN list, a Lemmy community,
   an arXiv query, an RSS URL, and so on).
2. **Channels** — user-defined views that combine sources and filters
   ("Rust", "AI research", "Gaming"). For You and Today are built-in views;
   All is seeded as a normal editable channel; Saved is a built-in shortcut.
3. **Ranking** — deterministic channel filters plus a local score driven by
   explicit actions, affinity, and optional semantic similarity. The user can
   hide or mute signals and reset the model.

The first usable version covered public link feeds, RSS/Atom, and a gallery
engine. The federated, research, and gaming templates followed once
storage, scheduling, and the reader were stable; the pipeline template catalog is now implemented on top of that engine. Channels, a deterministic ranker, and a local online learning layer are in
place; release packaging and polish are the remaining major phase.

## 2. Goals and non-goals

### Goals

- Read public content from a broad set of free sources without an account.
- One portable data file; no external database, broker, or model service.
- Reliable unattended ingestion: conditional requests, rate limits, backoff,
  per-source health, and no duplicate items.
- A reader that is fast on 50k items and useful on a phone.
- Personal ranking that is explainable, local, and easy to reset.
- A module that installs from a signed release with no runtime toolchain.

### Non-goals (v1)

- Posting, replying, voting, or any write-back to source platforms.
- Reading private/authenticated timelines. Anonymous public access only.
- Full-text article extraction by default. Reader mode is opt-in and fetches
  only when the user clicks it, through the safe client and a size cap.
- Multi-user accounts or sync between Feed installations. Orqella machine
  access is the only sharing mechanism.
- A hosted recommendation service or cross-user collaborative filtering.
- A general-purpose RSS-to-everything automation engine.

## 3. Product model

### 3.1 Sources

A source is one configured ingestion endpoint. The empty reader offers a public
RSS, Atom or JSON Feed URL first. Its example is offline. Subscribe sends one
request using the existing RSS template and starts scheduled fetching. Other
sources use the editor generated from pipeline-template metadata.

Examples:

| Template | One source is... |
| --- | --- |
| `hackernews` | a list: top, new, best, ask, show, jobs, or a search query |
| `lobsters` | hottest, newest, or a tag |
| `rss` | one feed URL (RSS, Atom, or JSON Feed) |
| `json` | one public JSON endpoint plus a declarative field mapping |
| `bluesky` | a custom feed AT-URI, or one author's feed |
| `mastodon` | an instance plus a hashtag, public timeline, trends, or one author |
| `lemmy` | an instance plus a community (or an instance-wide listing) |
| `piefed` | a PieFed instance plus a community/topic/feed |
| `steam` | one app ID and optional detected-language filter |
| `arxiv` | one search query or category set |
| `huggingface` | trending models, datasets, spaces, or daily papers |
| `youtube` | one channel |
| `github` | one repository plus releases, tags, or commits |

Sources have a user-editable name, labels (for channel rules), an interval, an
optional retention override, an enabled flag, a hidden flag, and health state.
A source can be paused without
deleting its items. A hidden source keeps polling. By default its sidebar row and all of its items
are excluded from every channel, search, and count. Enabling **Show hidden
sources, channels, and their items** reveals the row and includes those items
everywhere until the toggle is turned off. The source editor exposes the hidden toggle,
and the source manager can duplicate a source into a prefilled add form.
Sources may also sit in nested folders. A folder is purely organizational:
membership never changes which items a source contributes, and deleting a
folder re-homes its sources and child folders one level up.

### 3.2 Items

An item is a normalized row from one source. It keeps:

- stable identity: `(source_id, external_id)` plus a canonical URL;
- display data: title, author, published time, summary, sanitized content,
  language, tags, media, score/comments if the source exposes them;
- local state: read, saved, hidden, seen count, last shown, dwell;
- provenance: the original URL, source template, and a raw payload for debugging.

Cross-posted links (the same article submitted to HN and Lobsters) are grouped
by canonical URL for display. Grouping must never discard local state.

### 3.3 Channels

A channel is a saved view with source membership plus filter rules. Source
membership lives in the `channel_sources` join table; the API accepts a
`sources` array and maintains the join transactionally. The filter document
holds everything else:

```json
{
  "labels": ["ai"],
  "folder_ids": ["b2d1c7a4-…"],
  "explicit_sources": true,
  "include_tags": ["rust", "systems"],
  "exclude_tags": ["crypto"],
  "include_keywords": ["compiler"],
  "exclude_keywords": ["hiring"],
  "include_authors": [],
  "exclude_authors": [],
  "include_domains": ["arxiv.org"],
  "exclude_domains": [],
  "languages": ["en"],
  "media_only": false,
  "max_age_hours": 168
}
```

`folder_ids` selects source folders. A source matches when it lives in any
selected folder or one of its descendants, so selecting a parent folder also
covers its subfolders. Multiple folder ids are ORed. Folder rules are ANDed
with labels and the item-level rules.

The `sort` lives on the channel row (`new` or `top`), not in the filter JSON.
If `channel_sources` has no rows and `explicit_sources` is false, the channel
applies to all enabled sources. If it has no rows and `explicit_sources` is
true, the channel matches nothing; this prevents deleting the last selected
source from silently turning a channel into "everything". Channels are cheap
rows; the list query applies the filters in SQL and orders the result. M4 step 1 is chronological/top; the learned ranker is the next
slice. For You, Today, and Saved are virtual built-ins; All is an ordinary
seeded channel and can be edited or deleted:

- **All** — a seeded ordinary channel with every enabled source, chronological
  by default; editable or deletable like any custom channel.
- **For You** — every enabled source, ranked by the local recommender.
- **Today** — the last 24 hours.
- **Saved** — items with `saved_at`, independent of source health and shown
  directly above the Sources section.

A channel is not a folder. The same item can appear in several channels, and
read/saved state is global. A custom channel also has a hidden flag. Its
`views_json` stores up to 12 named view filters. A view has a stable id/name,
optional source-label and source-folder requirements, and the same item-level
rules as a channel (tags, keywords, authors, domains, languages, media, max
age). Selecting a view merges those item rules into the channel filter and
applies source-label and folder constraints separately, so source membership
and the base filter remain in force. The view does not change the channel sort. A hidden
channel leaves the rail by default but keeps its rules, membership, and
position; the visibility toggle reveals it marked `hidden`. Because a channel
is a saved view rather than an item container, hiding one does not remove
items from All or other channels.

### 3.4 Wander decks

**Wander** is a source template for drawing random items from pools that are not
represented as individual sources. One `wander` source has a `decks` array, a
`samples` count per deck, and an optional Wikipedia language. Supported decks:

- **blogs** — `indieblog.page/dailyfeed?num=N`, a daily random selection from
  thousands of personal blogs.
- **curiosities** — N random Wikipedia article summaries for the configured
  language.
- **tech** — random stories from the Hacker News top list, with score and
  comment counts.
- **oldweb** — random results from Wiby's public JSON search using a local
  list of old-web queries such as `typewriters`, `fossils`, or `lighthouses`.

Every item is tagged `wander`, `wander-<deck>`, and the provider. The source
keeps its own item provenance in `raw_json`. A deck failure becomes a warning
and does not discard items from the other decks; the source only fails when
every selected deck fails. Deduplication uses the usual external id and
canonical URL rules.

A Wander channel can filter on `wander` and define item-tag views such as
Blogs (`wander-blogs`), Curiosities (`wander-curiosities`), Tech
(`wander-tech`), and Old web (`wander-oldweb`). The source rail stays small:
the sampled sites are not subscriptions. Wander uses documented JSON and RSS
endpoints rather than arbitrary HTML crawling.

```json
{
  "decks": ["blogs", "curiosities", "tech", "oldweb"],
  "samples": 2,
  "language": "en"
}
```

### 3.5 First run

The page starts with no sources and a short explanation. The user can add a
source, import OPML, or choose a preset in the add-source form (arXiv
categories, Hugging Face modes, Steam apps, YouTube channels, and GitHub
repos). Presets only pre-fill the form; nothing is fetched before the user
saves.

## 4. Architecture

```text
┌────────────────────────────────────────────────────────────────────┐
│ Orqella shell                                                      │
│  module page (opaque-origin iframe)                                │
│    window.orqella.call("backend.request", { method, path, body })  │
└───────────────────────────────┬────────────────────────────────────┘
                                │ daemon adds X-Orqella-Module-Token
┌───────────────────────────────▼────────────────────────────────────┐
│ feed-server (Rust, 127.0.0.1:$ORQELLA_MODULE_PORT)                 │
│                                                                    │
│  axum router ── token middleware ── JSON handlers                  │
│       │                                                            │
│       ├── reader/query service ── SQLite (data/feed.db, WAL, FTS5) │
│       ├── channel service ────────┘                                │
│       ├── ranker ──────────────── interest_weights, interactions   │
│       └── scheduler ── pipeline runner ── safe HTTP      │
│                              │                                     │
│                              ▼                                     │
│                     free public APIs / feeds                       │
└────────────────────────────────────────────────────────────────────┘
```

### Why a sidecar

The host APIs cannot run a scheduler, keep a database, or fetch arbitrary
public APIs. A sidecar is the supported Orqella mechanism for real server-side
work. It runs as the logged-in user, is sandboxed by default, and is started
and stopped with the module.

### Why Rust

- Ingestion is concurrent and long-running, with per-host rate limits and
  backoff. Tokio fits naturally.
- A single binary with bundled SQLite avoids Python venvs, system packages, and
  version drift.
- The data path is hot; Rust keeps memory predictable on a 50k-item store.
- The same code can later expose MCP tools or a CLI without a second runtime.

The cost is a slower first build and a per-platform release matrix. That is
acceptable for a data-heavy first-party module.

### Why SQLite

- One file, transactional, WAL, FTS5, JSON functions, excellent tooling.
- Bundled into the binary (`libsqlite3-sys` via SQLx), so no system SQLite
  dependency.
- Handles this workload (one user, 10–50 sources, 5k–50k items) without
  tuning.
- A key-value store would push filtering, pagination, counts, and full-text
  search into application code. SQLite is the smaller total system.

## 5. Storage

### 5.1 Location and durability

- Database: `<module>/data/feed.db`.
- `FEED_DATA_DIR` overrides the directory for tests and local experiments.
- `journal_mode=WAL`, `foreign_keys=ON`, `busy_timeout=5000`,
  `synchronous=NORMAL`.
- The directory is created with user-only permissions where the platform
  supports it; the DB file is not encrypted. Document full-disk encryption as
  the protection for reading history.
- A consistent export uses `VACUUM INTO`, not a raw copy of the live DB. Orqella
  backups include the module data directory; a WAL checkpoint before a backup is
  recommended, and the export endpoint is the safe path.

### 5.2 Schema (v1 target)

IDs are UUID v7 text (sortable, no coordination). Timestamps are RFC 3339 UTC
text for readability and lexicographic ordering. All foreign keys cascade on
delete except where noted.

```sql
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE sources (
  id                    TEXT PRIMARY KEY,
  kind                  TEXT NOT NULL,
  name                  TEXT NOT NULL,
  config_json           TEXT NOT NULL,
  labels_json           TEXT NOT NULL DEFAULT '[]',
  enabled               INTEGER NOT NULL DEFAULT 1,
  interval_seconds      INTEGER NOT NULL,
  retention_days        INTEGER,
  next_fetch_at         TEXT,
  etag                  TEXT,
  last_modified         TEXT,
  cursor_json           TEXT,
  last_fetch_at         TEXT,
  last_success_at       TEXT,
  last_error            TEXT,
  consecutive_failures  INTEGER NOT NULL DEFAULT 0,
  created_at            TEXT NOT NULL,
  updated_at            TEXT NOT NULL
);

CREATE TABLE items (
  id             TEXT PRIMARY KEY,
  source_id      TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  external_id    TEXT NOT NULL,
  url            TEXT,
  canonical_url  TEXT,
  dedupe_key     TEXT,
  title          TEXT NOT NULL,
  author         TEXT,
  author_url     TEXT,
  published_at   TEXT,
  fetched_at     TEXT NOT NULL,
  summary_html   TEXT,
  content_html   TEXT,
  content_text   TEXT,
  language       TEXT,
  tags_json      TEXT NOT NULL DEFAULT '[]',
  media_json     TEXT NOT NULL DEFAULT '[]',
  score          REAL,
  comments_count INTEGER,
  raw_json       TEXT,
  created_at     TEXT NOT NULL,
  updated_at     TEXT NOT NULL,
  UNIQUE (source_id, external_id)
);

CREATE INDEX items_published_idx ON items (published_at DESC);
CREATE INDEX items_recent_idx    ON items (COALESCE(published_at, fetched_at) DESC, id DESC);
CREATE INDEX items_source_idx    ON items (source_id, published_at DESC);
CREATE INDEX items_canonical_idx ON items (canonical_url);
CREATE INDEX items_dedupe_idx    ON items (dedupe_key);

CREATE TABLE item_state (
  item_id      TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  read_at      TEXT,
  saved_at     TEXT,
  hidden_at    TEXT,
  seen_count   INTEGER NOT NULL DEFAULT 0,
  last_shown_at TEXT,
  dwell_ms     INTEGER NOT NULL DEFAULT 0,
  updated_at   TEXT NOT NULL
);

CREATE TABLE channels (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  filter_json TEXT NOT NULL,
  sort        TEXT NOT NULL DEFAULT 'recommended',
  position    INTEGER NOT NULL DEFAULT 0,
  enabled     INTEGER NOT NULL DEFAULT 1,
  hidden      INTEGER NOT NULL DEFAULT 0,
  views_json  TEXT NOT NULL DEFAULT '[]',
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);

CREATE TABLE provider_credentials (
  id          TEXT PRIMARY KEY,
  kind        TEXT NOT NULL,
  name        TEXT NOT NULL,
  inject      TEXT NOT NULL DEFAULT 'bearer',
  header_name TEXT,
  secret_json TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);

CREATE TABLE provider_tokens (
  credential_id TEXT PRIMARY KEY REFERENCES provider_credentials(id) ON DELETE CASCADE,
  token_json    TEXT NOT NULL,
  expires_at    TEXT,
  updated_at    TEXT NOT NULL
);

CREATE TABLE folders (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  parent_id   TEXT REFERENCES folders(id) ON DELETE CASCADE,
  position    INTEGER NOT NULL DEFAULT 0,
  hidden      INTEGER NOT NULL DEFAULT 0,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);

CREATE TABLE channel_sources (
  channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  source_id  TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  PRIMARY KEY (channel_id, source_id)
);

CREATE TABLE interactions (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id   TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  kind      TEXT NOT NULL,
  value     REAL NOT NULL DEFAULT 1,
  surface   TEXT,
  created_at TEXT NOT NULL
);

CREATE TABLE interest_weights (
  feature    TEXT PRIMARY KEY,
  weight     REAL NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE embeddings (
  item_id    TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  model      TEXT NOT NULL,
  dim        INTEGER NOT NULL,
  vector     BLOB NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE embedding_clusters (
  item_id    TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  cluster_id INTEGER NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE fetch_runs (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  source_id    TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  started_at   TEXT NOT NULL,
  finished_at  TEXT,
  status       TEXT NOT NULL,
  http_status  INTEGER,
  items_seen   INTEGER NOT NULL DEFAULT 0,
  items_new    INTEGER NOT NULL DEFAULT 0,
  error        TEXT,
  duration_ms  INTEGER
);
```

Search uses FTS5 when available:

```sql
CREATE VIRTUAL TABLE items_fts USING fts5(
  item_id UNINDEXED,
  title,
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);
```

The application writes items and their FTS row in one transaction. A build
smoke test checks `CREATE VIRTUAL TABLE ... USING fts5`; if a platform binary
lacks FTS5, the query layer falls back to indexed `LIKE` and records a warning
in `/api/v1/status`. This is a portability hedge, not the expected path.

### 5.3 Retention

| Data | Default | Rule |
| --- | --- | --- |
| Items | 90 days | Deleted unless saved; configurable 7–365 days |
| Raw source payloads | 7 days | Nulled before the item is deleted |
| `fetch_runs` | 30 days | Aggregated status remains in `sources` |
| Interactions | 365 days | Learned weights persist; raw rows age out |
| Saved items | forever | Explicit unsave makes them eligible again |
| Embeddings | item lifetime | Deleted with the item |

A daily maintenance task prunes, runs `PRAGMA optimize`, and checkpoints WAL.
`VACUUM` runs when free pages exceed 10% of the file, at most monthly.

### 5.4 Migrations

- SQLx numbered migrations in `backend/migrations/`.
- Forward-only. Every migration must work on a DB created by the previous
  release, not just on an empty database.
- A pre-migration copy (`feed.db.pre-<version>`) is made before any migration
  that drops or rewrites data. Normal schema additions do not need a copy.
- The `meta` table stores an installation ID and the last maintenance/export
  timestamps; SQLx's `_sqlx_migrations` table is the schema authority.

## 6. Ingestion

### 6.1 Pipeline engine

Every source runs through one declarative pipeline runner. A pipeline is a
versioned JSON document containing a fixed sequence of steps:

```json
{
  "version": 1,
  "steps": [
    { "type": "http", "id": "page", "url": "https://example.com/api" },
    { "type": "map", "id": "items", "from": "page", "mapping": { "id": "id", "title": "title" } }
  ],
  "pagination": { "type": "none" },
  "backfill": { "type": "none" }
}
```

Supported steps are `http`, `feed`, `expand`, `resolve`, `transform`, `filter`,
`map`, `fallback`, and `sample`. There is no scripting or expression language.
Templates in `backend/src/pipeline/templates.rs` build a pipeline document from
user fields; the pipeline itself is authoritative once saved.

The runner supplies the safe HTTP client, shared per-host limiter, request and
byte budgets, cursor state, ETag/Last-Modified only on the first scheduled
request, and the final normalized item collection. Steps never write to the
database.

`AdapterError` classes remain because the scheduler reacts differently:

| Class | Example | Behavior |
| --- | --- | --- |
| `Transient` | timeout, connection reset, 5xx | Backoff with jitter; retry |
| `RateLimited` | 429, `Retry-After` | Wait at least the advertised delay |
| `Auth` | 401/403 on an auth-required provider | Mark `needs_attention`; do not retry fast |
| `InvalidConfig` | bad pipeline/schema/URL | Disable scheduling until edited |
| `Parse` | unexpected JSON/feed shape | Backoff; surface a warning with the source |
| `Permanent` | 404 for a removed endpoint | Backoff long; UI offers edit/remove |

### 6.2 Safe HTTP client

All egress uses one `SafeClient` wrapper around reqwest:

- `http`/`https` only; reject URLs with userinfo or non-http schemes.
- Resolve the host, reject loopback, private, link-local, multicast,
  unspecified, and cloud-metadata ranges (IPv4 and IPv6), then pin the resolved
  address for the request to prevent DNS rebinding.
- Manual redirects (max 5), re-checking every hop with the same rules.
- Connect timeout 10s, total timeout 30s, response cap 10 MB (2 MB for JSON
  APIs and media, configurable per pipeline), `Content-Encoding` support. Reader
  mode reads the first 2 MB and marks the article truncated rather than failing.
  Image bytes are cached in SQLite (256 MB / 5,000 rows, 90-day idle prune) and
  served to the page through the module-scoped media capability, never by
  browser-direct requests.
- A descriptive User-Agent with the module version and a project URL; no
  secrets.
- No automatic retries for non-idempotent requests. Feed/API reads are
  idempotent and may retry twice with jitter for transient errors.
- Honor `Retry-After` and per-host rate-limit headers.
- rustls, so the binary does not depend on OpenSSL. Certificate roots come
  from the platform verifier, with a bundled root store as a fallback if a
  target's trust store proves unreliable.

The same client is used for user-supplied RSS URLs, which is why the private
address rejection is mandatory. This protects local Orqella services, the
machine's metadata endpoint, and the user's LAN.

### 6.3 Scheduler

- A single scheduler task wakes every 15s and selects due sources:
  `enabled = 1 AND (next_fetch_at IS NULL OR next_fetch_at <= now)`.
- At most 4 fetches run concurrently; each host has its own limiter so one
  instance cannot monopolize the pool.
- Jitter is added to every interval (±10%) so a restart does not synchronize
  every source.
- Each run is recorded in `fetch_runs`. Success updates `last_success_at`;
  failure sets `last_error`, increments `consecutive_failures`, and computes
  `next_fetch_at` with exponential backoff (5m, 15m, 1h, 6h, capped at 24h).
- Manual refresh bypasses the schedule but not the per-host limiter; it uses a
  separate "user requested" lane so it is not blocked behind a long backoff.
- Shutdown cancels in-flight fetches and checkpoints WAL. A source run is
  atomic at the item level; a crash may lose a partial page but never corrupt
  the store.

### 6.4 Fetch lifecycle

1. Acquire the source lock (skip if a run is already in flight).
2. Send a conditional request (`If-None-Match`, `If-Modified-Since`) when the
   pipeline step supports it. A 304 updates `last_fetch_at` and finishes.
3. Parse the response into `NormalizedItem`s. Stop at the pipeline item cap
   (default 100 per run) or when a cursor is exhausted.
4. In one transaction:
   - upsert by `(source_id, external_id)`, updating mutable fields (score,
     comments, title, summary) but never local state;
   - insert new state rows with `read_at = NULL`;
   - compute `canonical_url` and `dedupe_key`;
   - update the FTS row;
   - update cursor, ETag, last-modified, and source health.
5. Commit, then update the scheduler's next-fetch time.

If a page yields no new items and the pipeline is cursor-based, the pipeline may
stop after the first page; if it is a "top N" list, it refreshes scores for the
known items and stops.

### 6.5 Normalization rules

- Titles: strip HTML tags, collapse whitespace, trim, cap at 500 characters.
- Authors: display name where available; keep the profile URL separately.
- Published time: source timestamp; fall back to fetched time. Store UTC.
- Summary: sanitized HTML (limited tags) plus a plain-text version for search
  and ranking.
- Content: only what the source provides. No article fetch in v1.
- Tags: source tags plus template-derived labels (e.g., arXiv category, Steam
  feed name, GitHub repo).
- Media: image/video URLs and alt text; no bytes are stored.
- Dedupe:
  - `canonical_url`: lowercase scheme/host, strip `utm_*`, `fbclid`, `gclid`,
    fragment, default ports, and common tracking parameters; resolve `http` to
    `https` for comparison only.
  - `dedupe_key`: canonical URL when present; otherwise a normalized
    title+domain hash.
  - Cross-source groups are computed at query time by `dedupe_key`; the reader
    shows one primary item and "also on" badges. Saved/read state applies to
    the primary item; the API can return group members.

### 6.6 Rate limits and politeness

| Source | Default interval | Constraint |
| --- | --- | --- |
| Hacker News | 5 min | Cap item lookups per run; Algolia for lists |
| Lobsters | 10 min | One request per configured feed |
| RSS | 30 min | Conditional GET; honor `Retry-After` |
| Custom JSON | 30 min | Declarative mapping; conditional GET; 10 MB cap |
| Bluesky | 10 min | Public AppView per-IP limits; conservative |
| Mastodon | 15 min | 300 requests / 5 min per IP; honor headers |
| Lemmy | 15 min | Per-instance; one community per source |
| PieFed | 15 min | Per-instance; conservative |
| Steam | 30 min | One request per app |
| arXiv | 24 h | 3 s between calls; once/day per query |
| Hugging Face | 60 min | Public Hub API; conservative |
| Twitch | 30 min | App token; live + VOD endpoints; Helix points |
| YouTube | 60 min | Channel RSS; optional Data API key for upload history; one page per fetch |
| GitHub | 60 min | Atom feeds; conditional GET |
| AniList | 60 min | GraphQL; one page per fetch; ID high-water for new entries |

Adapters can declare a higher minimum; the scheduler never goes below it. The
UI shows the effective interval and the next run. The rail's **Auto: on/off**
switch persists in `meta`; scheduled refreshes stop while it is off, but
manual refresh and backfill continue to work. Independently of that
per-source interval, the scheduler spaces requests to the same host by 750 ms
(2 s for manual refresh and backfill) and groups common `www`/mobile prefixes
into one bucket. Fifty YouTube channels therefore refresh as a polite series
rather than a burst. A 429 from any source also cools down the whole host for
the `Retry-After` window (60 s floor, 1 h cap), so sibling sources do not keep
retrying into the limit.

## 7. Pipeline templates

A source is a **pipeline** plus optional template metadata:

- The pipeline is the engine-facing document: fixed steps, pagination,
  backfill, and limits.
- The template is editor metadata and a builder: fields, defaults, labels,
  content mode, and the starting pipeline document.

The add-source dialog lists templates and generates fields from their metadata.
Saving a template source stores the expanded pipeline, the template id, and the
params. Editing the fields rebuilds the pipeline; editing the JSON directly
makes the source custom. The pipeline is always authoritative.

Built-in templates cover:

1. `rss` and `json` — feeds and public JSON APIs
2. `lobsters`, `github`, `arxiv` — documented list/search feeds
3. `hackernews`, `huggingface`, `anilist` — hydrated or paginated catalogs
4. `steam`, `civitai` — app news and gallery listings
5. `bluesky`, `mastodon`, `lemmy`, `piefed` — federated social protocols
6. `youtube`, `twitch` — channel and video sources
7. `wander` — local discovery sampling

Templates live in `backend/src/pipeline/templates.rs`. Add a template only when
a documented public read path needs a step combination the existing templates
cannot express. The setup workflow and mapping format are documented in
[`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md).

## 8. Ranking

### 8.1 Philosophy

Feed is not trying to maximize engagement. The goal is "show me the items I
would have chosen to read, without hiding the rest." The ranker is therefore:

- **Transparent**: every score decomposes into named features.
- **Reversible**: reset interests, mute a source/tag/author, switch to
  chronological.
- **Diverse**: caps per source/author/domain and an exploration budget.
- **Local**: no behavioral data leaves the machine.

### 8.2 Candidate set

For a channel, the SQL query applies hard filters:

- enabled sources, channel membership/labels;
- source folder filter, including every descendant folder;
- not hidden;
- published/fetched within `max_age_hours` (default 14 days for For You);
- include/exclude tags, keywords, authors, domains, languages, media;
- optional unread-only.

The candidate set is capped at 5,000 items (most recent first) before ranking.
Migration 0015 indexes the feed's effective timestamp and id. The recent
embedding lookup walks items in that order and stops after the requested
number of matches instead of sorting every stored vector.

### 8.3 Features

Deterministic features are computed from the item and its source:

| Feature | Meaning |
| --- | --- |
| `freshness` | exponential decay by source half-life |
| `engagement` | `log1p(score) + log1p(comments)`, normalized per source |
| `source_affinity` | deterministic affinity from local interactions on the source |
| `kind_affinity` | deterministic affinity from local interactions on the kind |
| `tag_affinity` | mean affinity for the item's tags |
| `author_affinity` | deterministic affinity for the author |
| `domain_affinity` | deterministic affinity for the URL host |
| `semantic_similarity` | cosine similarity to the local explicit-interest vector |
| `semantic_cluster` | local k-means cluster over item embeddings |
| `channel_match` | boost for explicit channel sources/labels |
| `seen_penalty` | `min(seen_count, 5) * w_seen` without an open |
| `read_penalty` | large negative for already read, unless "show read" |
| `saved_boost` | saved items sort first in Saved, not in For You |
| `exploration` | small random jitter for exploration candidates |

Freshness half-lives are source-specific: news 6h, social 12h, blogs 3d,
research 3d, releases 7d, games 7d. These are priors, not hard rules.

### 8.4 Score v1 (hand-tuned)

```text
base = 0.40 * freshness
     + 0.05 * engagement
     + 0.15 * channel_match
     + 0.15 * (tag_affinity + author_affinity + domain_affinity) / 3
     + 0.15 * (source_affinity + kind_affinity) / 2
     + 0.10 * semantic_similarity
     - 0.15 * seen_penalty
     - 0.50 * read_penalty
```

The implemented `rank.rs` uses this formula. Affinity is a `tanh` of local
interaction events (save, more-like, open-original, less-like, open, long
dwell). Hides are not included. Missing affinity is neutral. Values are
normalized before weighting, and the formula is covered by unit tests.

### 8.5 Online learning

The local logistic layer is implemented in `rank.rs` and `interest_weights`:

- Strong positive: save, more-like, and open-original.
- Negative: unsave and less-like.
- Weak positive: dwell >= 20s (label 0.65 at 0.2x the explicit-action rate).
- Neutral: reader open, dwell < 20s, hide/unhide, mark-read, and impressions.
- Hides are a visibility control and never train the ranker or the affinity
  snapshot.
- Explicit positive and negative items train a pairwise RankNet-style update
  when both sides exist: `w += learning_rate * sigmoid(score_negative -
  score_positive) * (x_positive - x_negative)`. Without an opposite example,
  the pointwise update `w_f += learning_rate * (label - p) * x_f` is used.
  Bias and weights are clamped to ±5, and the rate decays as interactions
  accumulate.
- The model influence is `blend = min(1, learned_events / 50)`, mixed with the
  hand-tuned score. Before the first learned event the hand-tuned score is used
  unchanged, so existing interaction history does not flatten the feed on
  upgrade.
- Weights decay with a 180-day half-life from `updated_at` when loaded.
- `POST /api/v1/rank/reset` deletes learned weights and interaction signals;
  read/saved/hidden state stays.
- The UI shows "based on N interactions" and a reset button under Sources.
- The offline replay harness (`feed-server eval`) trains on the first 70% of
  labeled interactions by time and evaluates on the held-out 30%.

The sparse feature set is:

```text
source:<id>  kind:<kind>  tag:<tag>  author:<name>  domain:<host>
lang:<code>  media:image
```

That is deliberately content-based and local: there is one user and no server
to pool data.

### 8.6 Diversity and exploration

Greedy selection after scoring:

- At most 2 items per source, 2 per author, 3 per domain, and 4 per semantic
  cluster in the last 20 selected items. The first 100 positions are
  diversified; the remaining candidates follow in score order. If the candidate
  set cannot satisfy the caps, it is filled in score order (relaxation).
- 1 in 20 slots (5%) is reserved for exploration, preferring a deferred item
  from a semantic cluster not represented in the recent window, then a new
  source.

This prevents a single prolific source or a single interest from taking over
the page without hiding content.

### 8.7 Local semantic embeddings

- `model2vec-rs` loads a pinned static embedding model
  (`minishlab/potion-base-8M`, 256 dimensions) from `data/models/`. The first
  download is about 30 MB and is checksum-verified. The model is opt-in via
  **Semantic embeddings and related items**.
- A background worker embeds recent items from title, body text, and tags in
  batches, storing f32 vectors in `embeddings`. A k-means pass assigns
  `embedding_clusters`, capped at 24 clusters, when enough vectors change.
- The interest vector is a time-decayed weighted mean of explicit positive
  embeddings minus explicit negative embeddings. Long dwell contributes at
  0.1; hides contribute nothing.
- Cosine similarity is one ranking feature. The reader's **Related** list uses
  nearest neighbours over recent vectors.
- Everything is local. No text or vector is sent to a model service, and the
  default install stays keyword/tag-only until the user enables the model.

### 8.8 Evaluation

- Offline replay: train on the first 70% of labeled interactions by time, test
  on the last 30%; compare nDCG@20, precision@10, recall@50, AUC, diversity,
  and source coverage against chronological and engagement-only baselines.
- `feed-server eval [--json]` runs the replay without starting the HTTP server,
  using `FEED_DATA_DIR` (or `data/`) to find `feed.db`.
- The UI exposes the learned-event count, blend, reset, and semantic indexing
  status. There is no hidden model.
- Never optimize for raw click-through alone; saves, more-like, and
  open-original are stronger than dwell, and the diversity caps are part of the
  objective.

## 9. HTTP API

All routes require `X-Orqella-Module-Token`. The sidecar binds loopback only.
Responses are JSON; errors use:

```json
{ "error": { "code": "invalid_config", "message": "..." } }
```

### 9.1 Endpoints

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/health` | Liveness + version; 503 if the DB is unavailable |
| GET | `/api/v1/meta` | Version, features, pipeline examples |
| GET | `/api/v1/status` | Counts, DB/WAL size, source health, scheduler state |
| GET | `/api/v1/items` | Paginated items; filters and sort |
| POST | `/api/v1/items/fetch-more` | Refresh or backfill sources behind the current channel when local items run out |
| POST | `/api/v1/items/read-all` | Mark the active channel/source/search unread items read |
| GET | `/api/v1/items/hidden` | Hidden items for the restore manager |
| GET | `/api/v1/items/:id` | Full item, sanitized content, group members |
| POST | `/api/v1/items/:id/state` | Set read/saved/hidden |
| POST | `/api/v1/items/:id/interactions` | Record open/dwell/save/hide/more/less |
| POST | `/api/v1/impressions` | Batch seen counts for a rendered page |
| GET | `/api/v1/items/:id/related` | Semantically related items from local embeddings |
| POST | `/api/v1/items/:id/reader` | Opt-in safe article extraction |
| GET | `/media?url=...` | SSRF-safe, cached image bytes for the module media capability |
| GET | `/api/v1/search` | FTS search with the same filters |
| GET | `/api/v1/sources` | List sources with health |
| POST | `/api/v1/sources` | Create a source from a pipeline or template + params |
| GET | `/api/v1/sources/:id` | One source |
| PATCH | `/api/v1/sources/:id` | Edit name/pipeline/labels/interval/enabled |
| DELETE | `/api/v1/sources/:id` | Delete source and its items |
| POST | `/api/v1/sources/:id/refresh` | Request an immediate run |
| POST | `/api/v1/sources/:id/backfill` | Fetch one older upstream page |
| POST | `/api/v1/sources/test` | Fetch a sample without saving |
| GET | `/api/v1/pipeline/editor-schema` | Complete editor metadata and example pipelines |
| POST | `/api/v1/sources/pipeline/build` | Expand template params into a pipeline document |
| POST | `/api/v1/sources/pipeline/validate` | Validate a pipeline and return structured errors |
| POST | `/api/v1/sources/pipeline/trace` | Fetch a bounded sample and optional step previews |
| GET | `/api/v1/folders` | List source folders |
| POST | `/api/v1/folders` | Create a source folder |
| PATCH | `/api/v1/folders/:id` | Rename or move a source folder |
| DELETE | `/api/v1/folders/:id?delete_sources=true` | Delete a folder; by default re-home sources, optionally delete the source subtree |
| GET | `/api/v1/channels` | Built-ins + user channels with counts and hidden flags |
| POST | `/api/v1/channels` | Create a channel |
| PATCH | `/api/v1/channels/:id` | Edit a channel |
| DELETE | `/api/v1/channels/:id` | Delete a channel |
| POST | `/api/v1/channels/reorder` | Reorder user channels |
| POST | `/api/v1/channels/preview` | Preview counts for unsaved filters |
| GET | `/api/v1/rank/status` | Learned-event count, blend, and weight count |
| POST | `/api/v1/rank/reset` | Clear learned weights and interactions |
| GET | `/api/v1/credentials` | Connection metadata (never secrets) |
| POST | `/api/v1/credentials` | Add a local connection |
| PATCH | `/api/v1/credentials/:id` | Rename, retarget, or replace a connection |
| DELETE | `/api/v1/credentials/:id` | Delete an unused connection |
| POST | `/api/v1/credentials/:id/test` | Validate a connection secret |
| POST | `/api/v1/scheduler/auto` | Pause or resume scheduled source refresh |
| POST | `/api/v1/maintenance/prune` | Run retention and size pruning now |
| POST | `/api/v1/maintenance/backup` | Create a `VACUUM INTO` backup |
| GET | `/api/v1/export?format=json\|opml` | Consistent source data export |
| POST | `/api/v1/import` | OPML or legacy JSON source import |
| POST | `/api/v1/config/export` | Build a selected feed/channel config JSON |
| GET | `/api/v1/config/exports/:id` | Download a prepared config JSON |
| POST | `/api/v1/config/inspect` | Load and validate a config from content or URL |
| POST | `/api/v1/config/import` | Add selected feeds and channels |
| POST | `/api/mcp/state` | MCP snapshot: sources without configs, channels, folders |
| POST | `/api/mcp/catalog` | MCP editor schema, example pipelines, and filter shape |
| POST | `/api/mcp/create-source` | MCP source creation |
| POST | `/api/mcp/create-channel` | MCP channel creation |
| POST | `/api/mcp/add-sources` | MCP add existing sources to a channel |
| POST | `/api/mcp/create-folder` | MCP folder creation |

### 9.2 List query

`GET /api/v1/items` parameters:

- `channel` — built-in id (`for-you`, `today`, `saved`), a channel UUID, or the
  legacy hidden `all` route used for source views.
- `source` — source UUID (repeatable or comma-separated).
- `sort` — `recommended`, `new`, `top`. For You defaults to `recommended`
  when the recommendations setting is on.
- `state` — `unread`, `saved`, `all`. The API defaults to unread; the page
  requests `all` because read/unread is no longer a visible mode.
- `view` — optional named view-filter id for a custom channel. Its rules are
  ANDed with the channel's base filter.
- `include_hidden_sources` — include items from sources marked hidden. The UI
  sends this while **Show hidden sources, folders, channels, and their items**
  is enabled.
- `q` — full-text query.
- `cursor` — opaque base64 `(published_at, id)` cursor.
- `limit` — capped at 100 (default 30).
- `include_counts` — defaults to `true`. With `false`, skip the library
  aggregation and omit `counts`; items, ordering and cursor are unchanged.
  `GET /api/v1/channels` accepts the same flag to omit `total_count` and
  `unread_count` from each channel while retaining its filters and views.
- `include_read` — boolean; overrides `state` for channel previews.
- `max_age_hours` — optional override.

Response:

```json
{
  "items": [
    {
      "id": "019...",
      "source": { "id": "019...", "kind": "lobsters", "name": "Lobsters" },
      "title": "...",
      "url": "https://...",
      "author": "...",
      "published_at": "2026-12-07T12:00:00Z",
      "summary": "<p>...</p>",
      "has_reader_content": true,
      "tags": ["rust"],
      "score": 42.0,
      "comments": 18,
      "state": { "read": false, "saved": false, "hidden": false }
    }
  ],
  "next_cursor": "...",
  "counts": { "unread": 123, "total": 456 },
  "generated_at": "2026-12-07T12:00:00Z"
}
```

`has_reader_content` is false for link-only items and for YouTube/Twitch
videos whose only media is a poster frame. The page uses it to open those
items externally in the original click, before the detail request can consume
the browser's user activation.

Related items are fetched on demand from `/api/v1/items/:id/related` and are
not embedded in list responses.

### 9.3 Cursors and pagination

Cursors encode the last `(published_at, id)` and the sort mode, then are
HMAC-signed with an in-memory key or simply base64-encoded with validation.
They are not security boundaries; they only prevent malformed queries. Items
inserted after the first page do not disturb the cursor. The client resets the
cursor when the channel changes.

When the cursor is exhausted, **Load more** calls
`POST /api/v1/items/fetch-more`. The endpoint resolves the visible channel or
source view to its source scope, picks up to three enabled sources that are
least recently fetched, and fetches one more page from each. Kinds with real
backfill use the backfill path; pipelines without it refresh their current window.
The source scope respects channel labels, source folders and subfolders, view
source-label/folder constraints, explicit source membership, and the
hidden-sources visibility flag. Saved has no fetch path. The response includes
only the newly inserted items that match the current channel, view, and search,
so the client appends them below the previous bottom and reveals the new batch
without jumping back to the top.
**Load more** appears only when the list is near its bottom, or when the list is
short enough that it does not scroll. YouTube reports a note because its public
channel feed stops at the latest 15 videos.

### 9.4 Pipeline editor metadata

`GET /api/v1/pipeline/editor-schema` returns the complete editor contract:
variables, field kinds, step groups and step fields, all pagination modes,
limits, output, mapping sections, condition operators, transforms, auth,
triggers, content modes, and full example pipelines. The Rust schema is the
only field list; the UI renders descriptors and does not duplicate it.
Completeness tests compare the metadata against serialized schema structs, so
adding a pipeline field without editor metadata fails the test suite.

`POST /api/v1/sources/pipeline/validate` returns HTTP 200 with either
`{ "valid": true, ... }` or `{ "valid": false, "errors": [{ "path",
"message" }] }`. `path` is a dotted field name when it can be derived from the
validator message. `POST /api/v1/sources/pipeline/trace` accepts
`include_outputs` and returns one bounded preview per step. Previews contain
output data only, never request headers, credentials, or module tokens.

### 9.5 Refresh and source testing

- `POST /api/v1/sources/:id/refresh` returns `202` with a run id; the UI polls
  `/api/v1/status` or receives the next list refresh.
- `POST /api/v1/sources/test` fetches one page with a 15s timeout, does not
  write items, and returns a sample title plus any warning. This is the "Test"
  button in the add-source form.
- `POST /api/v1/sources/:id/backfill` fetches one older upstream page for
  Bluesky, Mastodon, Lemmy, PieFed, and Hugging Face daily papers. Scheduled
  polls still fetch the first page, so backfill cannot miss new items.
- Backfill requests do not send or persist the scheduled page's ETag or
  Last-Modified value; scheduled conditional fetches stay valid.
- Editing or deleting a source waits for that source's in-flight fetch, so an
  old response cannot restore stale cursor or validator state.
- A recurring source failure records `last_error_kind`; auth and invalid-config
  errors (or two consecutive failures) set `needs_attention` in the source
  view. The UI shows a badge; editing the config clears the error and resets
  backoff.

## 10. UI

### 10.1 Layout

On entry, load preferences and metadata together. Once visibility and media
preferences are known, request the first For You page and the navigation
rail without counts, alongside source and status requests. Populate badges
from the counted channel response in place. A delayed count must not replace
the list, move focus, or undo a channel switch. The overview card also
renders stories independently of library statistics.

Desktop:

```text
┌──────────────┬──────────────────────────────┬───────────────────────────┐
│ Channels     │ Item list                    │ Reader                    │
│  For You     │  [source] Title       2h     │  Title                    │
│  Today       │  summary…                    │  by author · source       │
│  All         │                              │  sanitized content        │
│  Rust        │  ...                         │  tags · related           │
│ Saved        │                              │                           │
│ Sources      │                              │                           │
│  HN          │                              │                           │
│  Lobsters    │                              │                           │
└──────────────┴──────────────────────────────┴───────────────────────────┘
```

Mobile: one column. The navigation rail is a full-height sheet; Channels and
Sources each scroll inside their own bounded area so a long channel list cannot
overlap the source list. The list is primary; the reader opens as a full-screen
sheet. The overview card uses the same API and shows the three latest For You
items plus source, item, and saved counts.

### 10.2 Interactions

- Click opens the reader when the item has readable text or displayable media,
  and marks read after the configured delay (default 5s; 0 disables automatic
  marking). Link-only items—including YouTube/Twitch videos with no
  description—open the original page directly instead of an empty pane, and
  are marked read immediately when auto-read is on. The item menu's **Reader
  mode** still forces the pane for an explicit extraction attempt. `m` toggles
  read immediately.
- Up/Down arrows and `j`/`k` move the active item. With the reader closed they
  only move the highlight. With it open they also update the pane and never
  open an external page. Space toggles the reader for the active or selected
  item; Enter or `o` opens the original page. `s` save, `h` hide, `r` refresh,
  `/` search, `Esc` close.
- Right-click a source, long-press it on touch, or press `Shift+F10`/the menu
  key on it to refresh it, pause/resume its scheduled polling, add it to a
  channel, or move it to a nested folder (including Top level).
- Right-click a folder (or long-press/Shift+F10) to **Rename** or **Delete**.
  Folder delete uses the in-page confirmation dialog; an optional checkbox
  deletes every source in the folder subtree and their items/saved state.
  Unchecked, sources and child folders move up one level.
- Right-click or long-press a feed item for Save/Unsave, Hide, More/Less like
  this, Reader mode/Feed view, Open original, and Copy link. The same menu
  opens from the reader pane. These actions are no longer duplicated in the
  reader header. **Copy link** uses the validated original URL. If the
  browser blocks clipboard writes and selection copy, leave the link selected
  in a read-only field for system Copy. Never request clipboard read access.
- Right-click or long-press a custom channel for **Configure…**. The
  empty-state action for a custom channel opens the same editor with the
  source picker focused, rather than the new-source form.
- The reader header is title, **Open original page**, and close. The action is
  present for every item with a safe URL, not just items without loadable
  content. Source name, author/time/engagement metadata, and tags sit in a
  collapsed **Source & tags** disclosure at the bottom, keeping the body area
  primary.
- The Sources **+** button opens **New source / New folder**. The rail foot
  gear button opens the **Sources and data** pane in the reader; the same pane
  holds source folders, connections, channels, hidden items, import, and
  maintenance. The rail foot has an **Auto: on/off** toggle for scheduled
  refreshes; manual refresh is unaffected.
- Save, hide, "more like this", and "less like this" update local state
  immediately and post the interaction in the background. Failures are shown
  in a toast; the optimistic state remains until the next load. Hiding offers
  a short Undo action before the item leaves the list for good.
- Impressions are batched (one request per rendered page, max 100 ids).
- The reader title is followed directly by the body. Source, author, published
  time, score/comments, and tags are available in a collapsed footer.
- When semantic embeddings are ready, a collapsed **Related** disclosure sits
  directly above **Source & tags** and opens into nearest-neighbour items. It
  is hidden when embeddings are off or no neighbours are available.
- More/less-like controls post interactions that feed the affinity snapshot
  and the online logistic update.
- **Reader mode** fetches the original page through the safe client, prefers
  `<article>`/`<main>`, strips page chrome, and sanitizes the result. It is not
  stored. The UI warns that the page host sees the request.
- Video items without a description open on the provider; a video with readable
  text can still open in Feed. Embedded players are deferred until mobile
  module origins can carry the loopback proxy token; see Orqella ADR 0008,
  "Mobile module-origin proxy handshake" (proposed, unimplemented).
- The AI/About panel explains reader mode, remote images, backups, and the
  absence of telemetry.
- A textual content warning is stored separately from the body and rendered
  as a collapsed disclosure; snippets and reader media stay inside the
  disclosure. Source-known sensitive media from gallery and community APIs is a
  separate flag: its list thumbnail is blurred, with no added warning text, and
  clicking the thumbnail reveals it.
  Textual CWs and sensitive-media flags can coexist.
- The navigation rail and reader pane have draggable splitters on wide screens;
  both widths persist in module storage and support keyboard arrow resizing.
  The rail splitter is hidden in the single-column mobile layout. The source
  manager scrolls with the reader pane; source and folder forms are modals.
- The list can show thumbnails from item media when both "Load images from
  source sites" and "Show feed thumbnails" are enabled. The sidecar fetches
  them through the safe client and a bounded SQLite media cache, then the
  module page loads them through Orqella's same-origin `media.capability`
  route. The browser never contacts the image host. The first visible
  thumbnails load eagerly; later ones are lazy. Media URLs pointing at loopback,
  private, link-local, or `.local`/`.internal` hosts are dropped.
- Sources can provide a small `preview_url` and a larger `url` per media item.
  Lists use the preview; the reader requests the larger image on demand. Both
  go through the same cache, so reopening an item does not redownload it. A
  single reader image spans the full reader width; multiple images use the
  two-column grid. Sensitive list thumbnails can be blurred with the
  per-install toggle; opened reader images are not blurred. Native image
  context menus are suppressed so the Tauri shell cannot replace the app with
  a bare image window.
- Feed bodies are rendered as sanitized HTML. HTML summaries are preferred;
  text-only bodies are parsed as Markdown before sanitization, so `**` and
  reference links do not leak into the reader or list snippets.
- External links use `target="_blank" rel="noopener noreferrer nofollow"`.

### 10.3 Source management

- Add source or folder: the Sources header **+** opens a two-item menu. Both
  actions open their modal directly; the **Sources and data** reader pane keeps
  the full folder manager.
- Add source: a full-height, schema-driven pipeline editor with outline,
  inspector, and health panes. The **Example** menu loads a complete pipeline;
  there is no connector selector and no per-site form. Steps are edited with
  structured controls for HTTP, feeds, hydration, resolution, transforms,
  filters, mappings, fallbacks, and sampling. Conditions, JSON trees, media
  filters, language detection, auth, every pagination mode, backfill, limits,
  and output mode have dedicated controls. Import/export and a read-only JSON
  view are available without making raw JSON the primary editor. See
  [`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md).
- Pipeline editor health: validation errors are inline and clickable in the
  Health pane. Trace fetches up to three items with bounded, redacted step
  previews and can insert output paths into path and template fields. Drafts
  persist locally until saved or discarded. Save is blocked by validation
  errors, not warnings.
- Edit source: same form; changing the interval or config resets backoff. A
  blank retention override uses the module default; a value from 1 to 3,650
  days applies only to that source.
- Source health: last success, last error, next fetch, item count, a manual
  refresh, and an "Older" action for backfill-capable pipelines. The source actions
  menu also offers Edit, Duplicate, and Delete from both the rail and the
  manager.
- Folders have an independent hidden flag. Hidden folders leave the rail by
  default and return with the shared visibility toggle, marked `hidden`.
  Folder branches whose sources are all hidden disappear with those sources
  when the toggle is off; a folder with no sources stays visible. Hiding a
  folder is organizational and never hides its items from All or other views.
- Source folders are optional nested groups. The source editor chooses a
  folder; the **Sources and data** pane creates, renames, moves, hides, and
  deletes folders. Its tree combines folders and sources in the same nesting
  as the rail. Folders start collapsed, each branch can be opened on its own,
  and **Expand all / Collapse all** switches the whole tree. Folder rows also
  have a context menu with Rename, Hide/Unhide, and Delete. Deleting a folder always
  re-homes child folders; by default sources move up one level, and an optional
  confirmation checkbox deletes every source in the subtree (including items
  and saved state). The rail starts with Sources collapsed and remembers the
  rail and folder expansion states.
- Delete source: confirmation explains that its items are deleted; saved items
  from that source are also deleted (there is no cross-source copy).

### 10.4 Channels

- **For You** and **Today** cannot be edited or deleted. **Saved** is a
  built-in shortcut. The seeded **All** channel is ordinary and can be edited
  or deleted. Custom channels have a **Configure…**
  context-menu action, which opens the editor and source picker. An empty
  custom channel also has **Add sources** and **Configure channel** shortcuts;
  feeding a built-in empty view still offers **Add source**.
- A channel editor exposes an **All enabled sources** toggle, source
  membership, labels, include/exclude tags and keywords, authors, domains,
  languages, media-only, max age, and sort. It also has a **View filters**
  section: named presets with optional required/excluded source labels and
  item-level rules. Up to 12 presets are stored per channel.
- While viewing a channel with presets, a chip row shows **All** plus each
  view. Toggling one reloads the channel with the view's rules; clicking the
  active chip or **All** clears it. The header eyebrow names the active view and
  an empty view offers to turn it off. Chips use the theme's panel, line, text,
  and accent colors rather than the browser button background.
- A live preview count ("42 items") is computed before saving. With the
  all-sources toggle off and no sources checked, the preview is zero and the
  saved channel stays empty.
- Built-in **Today** is the last 24 hours with the recommended sort.
- Destructive actions use the in-page confirmation dialog because sandboxed
  module iframes do not expose native `confirm()`.
- Hiding is a reversible per-item state, not a folder or deletion. A hidden
  item stays in `items`, keeps its read/saved state, is excluded from every
  channel/count, and is listed in **Sources → Hidden items** (latest 100) for
  restore. The hide toast offers Undo for a few seconds. Hiding records an
  interaction for the item's own visibility history, but the ranker and the
  affinity snapshot ignore it. Restoring records `unhide` for the same reason.
- A whole source can be hidden from its editor. Hidden sources leave the
  sidebar by default, but keep fetching. Their items are excluded from every
  channel, search, and count. **Show hidden sources, folders, channels, and
  their items** in the hidden-items section reveals their sidebar rows (marked
  `hidden`) and includes their content in all normal views and counts until
  the toggle is turned off. Individually hidden items remain hidden. The
  hidden-items restore list only contains individually hidden items.
- A custom channel can be hidden from its editor. It leaves the rail by
  default but keeps its filters, source membership, and position. The same
  visibility toggle reveals it marked `hidden`; the manager always lists it
  so it can be edited or unhidden. Hiding a channel does not hide any items,
  because channels are saved views rather than item containers.
- **Duplicate** on a source row opens the add-source form with the same kind,
  config, labels, interval, and enabled state; the name gets a `copy` suffix
  and the new source starts unhidden.
- Custom channels can be reordered with up/down controls in the manager,
  stored in `channels.position`. Built-in counts and custom channels are cached
  for 30 seconds.
- The maintenance panel shows current DB/WAL size against the configured
  limit, warns when saved text alone reaches it, and lets **Prune now** run
  retention plus size pruning immediately.
- **Export config** opens a picker of feeds and custom channels; selecting a
  channel includes its source configs, base filters (folder rules are written
  as portable folder paths), and named view filters.
  **Import config** accepts a file or direct URL, shows a validated preview,
  reports the channel's view-filter count, supports Select all, and auto-selects
  a channel's sources when the channel is chosen. The JSON download uses the
  `downloads` permission; the dialog also offers the JSON for copying if the
  permission is unavailable.
- Feed config JSON and OPML are separate sections in **Sources and data**
  because they carry different things. Config JSON carries sources, channels,
  filters, view filters, and folders; OPML carries RSS/Atom subscriptions only.
- The source context menu also offers **Move to folder**. It shows the nested
  folder tree with the current folder marked, expands the destination path,
  and moves the source immediately.
- The **Sources and data** pane includes an **Ask AI to add sources or
  channels** box. It starts the default Orqella agent with a prompt that points
  at the Feed MCP tools and a compact state summary; it never includes source
  configs or secrets.
- The **Sources and data** pane is a reader-pane surface, not a modal. It opens
  from the rail foot or an empty-list action, closes with the reader close
  control or Escape, and returns focus to the opener. Sources and folders stay
  visible; the remaining sections are collapsible disclosures with summary
  counts where useful. A sticky Settings bar keeps the close control reachable
  while scrolling. Source and folder editors open over the pane; saving returns
  to it and re-renders in place.
- The source context menu offers **Add to channel**. It lists custom channels,
  disables ones that already include the source (or already cover all
  sources), and updates the chosen channel's membership without opening the
  channel editor.
- **Saved** sits directly above the Sources section, outside the scrollable
  channel list. **For You** and **Today** carry a small accent dot so the
  built-in views read differently from custom channels. Hidden sources and
  folder branches are greyed without a HIDDEN badge in the rail.
- The rail shows channel and source totals, not unread counts. Read state is
  kept for ranking but has no visible controls or bulk actions.

### 10.5 Empty, error, and offline states

- No sources: explain the three-layer model and offer starter packs / OPML.
- Sidecar stopped or `backend` not granted: show a clear card with the exact
  Settings path and a Retry button. The page must not be blank.
- Source failing: the list still renders cached items; the source health panel
  explains the failure.
- No items in a view: show a calm empty state with a refresh or channel hint.
- Narrow screen: no horizontal scrolling; the reader is a sheet; long titles
  wrap.

### 10.6 Visual system

Use `/assets/theme.css`, `/assets/module.css`, and `app.css`. Theme tokens only
(`--bg`, `--panel`, `--ink`, `--muted`, `--line`, `--mint`, `--accent`,
`--amber`, `--red`, `--radius`, `--font-sans`, `--font-mono`). Use the shipped
primitives (`.card`, `.button`, `.field`, `.chip`, `.empty`, `.eyebrow`,
`.lede`, `.row`, `.spread`, `.wrap`, `.muted`, `.small`, `.mono`, `.grid-2`,
`.metric`, `.icon-button`) before adding module-specific styles.

Source badges use a small set of semantic colors derived from tokens; no
hard-coded palette. Respect `context.theme` for any canvas/chart surface.

## 11. Security and privacy

### 11.1 Trust boundaries

- The page iframe is untrusted from the daemon's point of view; it calls only
  `backend.request` and storage. It never receives the sidecar token.
- The sidecar is trusted code running as the user, but it treats every upstream
  payload as untrusted input.
- Source APIs are untrusted; their HTML, URLs, and JSON are validated.

### 11.2 Controls

- Token authentication on every route, constant-time comparison, loopback bind.
- Request body limit (2 MB, enough to re-import a full source export) and
  JSON depth/size limits. Imports insert atomically, so a failed batch leaves
  no partial sources behind.
- HTML allow-list (ammonia): no scripts, styles, iframes, forms, event handlers,
  `javascript:` URLs, or `data:` URLs except small images if explicitly allowed.
  Rewrite links with `rel` and `target`; strip `on*` attributes.
- SSRF guard described in §6.2; no exception for "trusted" sources.
- No shell execution, no file access outside `data/` and the module directory.
- No secrets in v1. If authenticated sources are added:
  - store tokens in `data/secrets.json` with mode `0600` (portable) or a future
    Orqella secrets API, never in `module.toml` or the UI;
  - redact tokens and headers from logs and errors;
  - show a "clear credentials" action;
  - document that the file is plaintext at rest.
- Outbound requests identify the module in the User-Agent; no browser cookies
  or tracking identifiers are sent.
- Remote images are opt-in. When enabled, they are loaded with
  `referrerpolicy="no-referrer"` and `loading="lazy"`; the source's image host
  sees the user's IP.
- No telemetry, analytics, crash upload, or remote config. The only network
  traffic is the configured sources and optional model downloads.

### 11.3 Content and legal

- Store only what the source API/feed provides; link to the original. Do not
  bypass paywalls, login walls, or robots controls.
- Honor each API's terms and rate limits. arXiv attribution: "Thank you to
  arXiv for use of its open access interoperability." Include this in the
  About panel and README.
- Do not use arXiv names/logos in a way that implies endorsement.
- YouTube channel RSS is undocumented and subject to YouTube's terms; treat it
  as an optional, user-enabled provider and be ready to remove it.
- The user is responsible for the sources they add; the module does not
  redistribute content.

## 12. Portability and operations

### 12.1 Packaging

- `backend/bin/feed-server` is the local-dev fallback path in `module.toml`.
- Release artifacts are `[[backend.artifacts]]` entries with a direct URL and
  SHA-256, or module-relative paths for private builds.
- Target matrix: `linux-x86_64`, `linux-aarch64`, `macos-x86_64`,
  `macos-aarch64`, `windows-x86_64`. Add `windows-aarch64` if demand exists.
- Build profile: `lto = "thin"`, `codegen-units = 1`, `strip = true`; release
  binary target under 30 MB. Use rustls, not OpenSSL. SQLite is bundled.
- macOS: sign/notarize the binary if distributing publicly; Gatekeeper may
  otherwise block downloaded artifacts.
- Windows: sign the executable to avoid SmartScreen warnings; the Job Object
  provides lifecycle/memory limits but not filesystem isolation.
- Sign the module repository with `orqella module sign`; publish the publisher
  key and trust instructions. Artifact hashes are independent of the module
  signature and must be updated whenever a binary changes.
- The module index pins a commit and the tree digest; the daemon verifies it.

### 12.2 Connections and auth steps

Anonymous sources remain the default. `provider_credentials` stores reusable
local connections. An auth step names a connection id, or falls back to the
source-level `config.credential_id`. `provider_tokens` caches short-lived
tokens for connection kinds that need them.

Connection kinds:

| Kind | Secret | Injection |
| --- | --- | --- |
| `token` | Bearer token | Bearer by default, or a chosen header/query name |
| `api_key` | API key | `X-API-Key` by default, or a chosen header/query name |
| `basic` | Username + password | `Authorization: Basic ...` |
| `twitch` | Client ID + Client Secret | Refreshed app token plus `Client-Id` |
| `youtube` | Data API key | `key` query parameter |

A pipeline auth step can override the connection's injection mode and name:

```json
{ "credential": "connection-id", "inject": "query", "name": "api_key" }
```

Empty `credential` uses the source-level connection. Empty `inject` or `name`
uses the connection's saved defaults. The pipeline format has no provider enum;
adding a new static connection kind does not require a new pipeline field.

- The API never returns `secret_json`; views expose kind, name, injection,
  source count, and whether a token is cached.
- Deleting a connection is blocked while any source references it.
- Secrets and cached tokens are plaintext in `feed.db`; use full-disk
  encryption and treat backups/exports as secrets.
- Twitch source configs hold a `credential_id`, `channel`, and `content`
  (`both`, `live`, or `vods`). The pipeline requests `/helix/users`,
  `/helix/streams`, and `/helix/videos` (archives and highlights) through the
  SSRF-safe client. `AuthManager` refreshes and caches the app token.
- YouTube source configs keep only `channel`. With a YouTube connection the
  pipeline pages the uploads playlist through the Data API and backfills older
  pages. Without one it reads the public channel RSS feed, limited to the
  latest 15 videos.
- Third-party video embedding is not used: the module shell CSP allows
  `frame-src 'self'`, so YouTube/Twitch iframes are blocked. Items open the
  provider page instead.

### 12.3 Sandbox

The sidecar needs only its module directory and network access. It does not
need host home access or credentials.

M1 sets `sandbox = false` because the daemon's default bwrap profile does not
bind `/run/systemd/resolve`; on hosts using systemd-resolved, `/etc/resolv.conf`
points there and DNS resolution fails inside the sandbox (observed during M1
smoke testing). The sidecar still reads only its module directory and does not
request host `read_paths`.

The platforms do not currently offer equivalent sandboxing: Linux uses
bubblewrap, macOS uses sandbox-exec, and Windows uses a Job Object for lifecycle
and memory limits but no filesystem isolation. Enabling `sandbox = true` would
therefore change behavior by platform and would not meet the
same-capabilities-everywhere requirement. Keep the module unsandboxed and
document the trust decision until Orqella has a cross-platform filesystem
boundary; do not treat unsandboxed as the long-term security goal.

### 12.4 Health and logs

- `/health` is cheap and checks the DB with `SELECT 1`; return 503 on failure.
- `/api/v1/status` returns version, uptime, schema version, DB/WAL bytes,
  item/source counts, per-source health, scheduler queue depth, last prune,
  and feature flags (FTS5, embeddings).
- Logs use `tracing` with source id/kind, run duration, HTTP status, and counts.
  Never log tokens, headers, or full bodies. Default `info`; `debug` is
  available in module settings.
- A sidecar log is captured by Orqella; the UI links to the health panel, not
  the raw log, for normal users.

### 12.5 Backup, retention, and size

- `POST /api/v1/maintenance/backup` runs `VACUUM INTO` under `data/backups/`
  and keeps the 20 newest backups; the UI exposes it in **Sources →
  Maintenance**.
- Retention deletes items older than their source's effective limit: the
  per-source `retention_days` override when set, otherwise the module-wide
  `retention_days` default. Saved items are always excluded. An item fetched
  within the last 24 hours is always kept, even when its published date is
  older than the effective window. Saved items are never deleted by retention
  or size pruning.
- `db_size_limit_mb` (0 disables) is a physical limit on `feed.db` plus its
  WAL. When exceeded, the maintenance pass clears disposable media cache,
  compacts the database, and then deletes the oldest unsaved items in bounded
  batches (at most 5,000 rows per pass, six passes, oldest first). Size
  pruning is an emergency path and does not use the one-day fetch grace. It
  stops if SQLite cannot compact, so a busy writer cannot cause an unbounded
  delete cascade. `saved_bytes` in status estimates stored text held by saved
  items; when saved data alone approaches the limit the UI warns to delete saved items
  or raise the limit.
- An item's stored payload is capped at 1 MiB in `normalize::prepare` (raw JSON
  is dropped first, then duplicated text/HTML is trimmed). This keeps one
  oversized feed item from forcing a large prune.
- Manual prune returns the retention and size-prune counts plus the remaining
  size, limit, saved item count, and saved-text estimate.
- `GET /api/v1/export?format=json` remains the legacy source-definition
  export; OPML remains the RSS subscription format. The config transfer
  endpoints use `orqella-feed-config` version 1 with `sources` and `channels`
  arrays. Sources carry `kind`, the complete `config` (pipeline document plus
  optional template/params/credential id), labels, enabled/hidden state,
  interval, retention override, and an optional folder path. Channels carry
  filters, sort, hidden/enabled state, `all_sources`, `source_keys`, folder
  paths, and complete view filters. Export auto-includes a selected explicit
  channel's sources. Import reuses identical local sources, rebuilds folders,
  previews validation errors, and gives duplicate channel names an
  `(imported)` suffix. A selected channel whose source keys were neither
  selected nor already local is skipped with an error rather than silently
  losing membership.
- Exports do not carry item state, cursors, source health, fetch history, or
  secrets. Credentials are referenced by id; an import fails if that id is not
  configured locally. Like the SQLite file itself, exported JSON can contain
  tokens embedded in custom source URLs; the UI warns that exports should be
  treated as secrets.
- Config JSON is written under `data/exports/` and downloaded through the
  daemon's prepared-download route, which requires the `downloads` permission.
  Direct-URL import is fetched through the SSRF-safe client with a 4 MiB cap.
- Orqella backups include `data/`; the DB is in WAL mode, so a live raw copy
  can miss the WAL. Use the backup action or stop the sidecar first.
- Restore: stop the sidecar, remove stale `-wal`/`-shm`, replace
  `data/feed.db`, start; migrations run.
- Keep the last pre-migration copy until the new version has started cleanly.

### 12.6 Agent tools (MCP)

- The module declares `mcp` in `module.toml`, plus a `[mcp]` section and
  per-tool JSON Schemas under `mcp/`. Tools are namespaced by Orqella as
  `module.feed.<name>`.
- Read tools: `state` (sources without `config`, channels, folders) and
  `catalog` (the complete editor schema, step and mapping fields, transforms,
  conditions, complete example pipelines, a pipeline contract and workflow,
  built-in channels, and filter shape). Source configs are deliberately
  omitted from `state` because custom API/RSS URLs may carry credentials.
- Mutating tools: `create_source`, `create_channel`, `add_sources_to_channel`,
  and `create_folder`. They reuse the same pipeline validation and repository
  paths as the UI/API. Mutating tools require Orqella's `dev` MCP profile; read
  tools work in the default `read` profile. The `mcp` permission remains the
  security boundary and every call is audited by the host.
- `catalog` is designed to be sufficient without docs: an agent can copy an
  example pipeline, edit its URL and mapping paths, and submit it as
  `kind: "pipeline"`. Validation errors name the failing field so the agent can
  repair the pipeline. See the AI agent section of
  [`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md).
- The MCP sidecar paths accept a JSON body and return JSON. They are ordinary
  token-protected sidecar routes; the daemon gateway forwards the tool
  arguments after the `mcp` grant.
- The starter config at `examples/feed-config-starter.json` doubles as the
  MCP/import smoke example: three public RSS sources, nested folders, and two
  channel definitions, with no credentials.
- **Ask AI to add sources or channels** in the Sources and data pane starts
  Orqella's default configured agent through the host `agent.prompt` hook with
  the Feed data directory as its root. The prompt tells the agent to call
  `module_feed_state` and `module_feed_catalog` first, then use the mutating
  Feed tools. It includes only counts, kind/folder/channel names, and the user
  request; source configs and secrets are not copied into the prompt. The
  separate `agent` permission must be approved in Settings → Modules → Feed.

### 12.7 Resource expectations

| Metric | Target |
| --- | --- |
| Idle memory | < 80 MB |
| Ingest memory | < 150 MB |
| Cold start | < 1.5 s |
| List query p95 | < 50 ms at 50k items |
| Rank p95 | < 100 ms for 5k candidates |
| DB size | < 250 MB for 50k items + 90 days |
| Binary | < 30 MB |

If the DB grows past ~1M items, revisit FTS/retention and consider a separate
archive file. That is outside the v1 envelope.

## 13. Failure modes

| Failure | User-visible behavior | Recovery |
| --- | --- | --- |
| Sidecar stopped / permission missing | Page shows a setup card; overview card says offline | Grant `backend`; retry |
| Source 401/403 | Source health "needs attention"; cached items remain | Edit config or remove |
| Source 429 | Backoff; "rate limited until ..." | Wait; honor Retry-After |
| Source parse/version change | Warning with source template; backoff | Template or pipeline update |
| SQLite locked/corrupt | `/health` 503; UI banner | Restart; restore backup |
| Disk full | Fetch fails; write error surfaced | Free space; prune |
| Clock skew | Freshness scores off; timestamps still ordered | Correct system clock |
| Network offline | Sources back off; cached items readable | Reconnect |
| FTS5 missing | Search falls back to LIKE; status warns | Use a build with FTS5 |
| Model download fails (optional) | Embeddings disabled; keyword ranking continues | Retry or disable |

## 14. Decisions and alternatives

| Decision | Choice | Alternatives considered | Why |
| --- | --- | --- | --- |
| Runtime | Rust sidecar | Python sidecar | No venv, predictable ingestion, single binary |
| Storage | SQLite bundled | JSON files, sled/redb, Postgres | Transactions, indexes, FTS, portability, no service |
| Search | FTS5 + LIKE fallback | Tantivy | One store, enough for 50k items |
| HTTP | axum + reqwest/rustls | actix, native-tls | Small, current, portable TLS |
| Feed parsing | feed-rs | hand-written XML | Handles RSS/Atom/JSON Feed |
| HTML | ammonia allow-list | raw HTML, DOMPurify in the page | Server-side trust boundary |
| Ranking | linear + online logistic + pairwise explicit updates | collaborative filtering, LLM ranking | One user, local, explainable |
| Embeddings | optional model2vec-rs static model | fastembed/ONNX, cloud embeddings, Ollama | Small local model, no service, optional download |
| Auth | anonymous first | OAuth/app passwords in v1 | Most public content works; avoids secrets |
| Scope | `hub` | `node`/`aggregate` | One ingestion point; recommendations are personal |
| UI | static HTML/CSS/JS | React/esbuild | No build step, small module, easy to audit |

## 15. Open questions

These are intentionally unresolved; defaults are noted so implementation can
continue.

1. **Hub vs node scope.** Default: `hub`, one Feed per Orqella hub. If the user
   wants separate reading histories per machine, switch to `node` and accept
   duplicate fetching. The DB is not synchronized either way.
2. **Authenticated timelines.** Default: later. Bluesky search/home, Mastodon
   home, and Reddit need credentials. Add them only with a secret-storage design
   and a clear warning.
3. **Embeddings.** Default: off. The pinned local static model can be enabled
   per install; measure whether semantic similarity materially improves offline
   nDCG before enabling it by default.
4. **Starter pack contents.** Default: curated but opt-in. The exact RSS/blog
   list should be chosen by the user, not hard-coded as a default subscription.
5. **Notifications/digest.** Default: none in v1. A daily "unread digest" card
   or MCP tool can come later; no push infrastructure.
6. **More MCP tools.** The current read/create tools are implemented. Future
   candidates are `feed.digest`, `feed.search`, and `feed.save`; all require
   the `mcp` permission and a sidecar endpoint.
7. **Retention.** Default: 90 days for items, saved forever. Revisit after
   measuring DB growth and actual reading patterns.
8. **Reddit.** Default: not in v1. Official API requires OAuth and app
   registration; RSS is unreliable/blocked. Revisit as an optional provider.
9. **Release remote.** Local repo now; publish under `orqella/feed` or the
   user's namespace when ready. Signing and artifact hosting are release tasks.

## 16. References

- Orqella module spec: https://github.com/orqella/orqella/blob/main/docs/MODULE_SPEC.md
- Orqella host API: https://github.com/orqella/orqella/blob/main/docs/HOST_API.md
- Orqella theme contract: https://github.com/orqella/orqella/blob/main/docs/THEME.md
- Source setup guide: [`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md)
- Implementation plan: [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md)
