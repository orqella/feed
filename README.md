<p align="center">
  <a href="https://orqella.io">
    <img src="logo.png" alt="Orqella" width="96">
  </a>
</p>

<h1 align="center">Feed</h1>

<p align="center">
  <a href="https://orqella.io">Website</a> ·
  <a href="https://github.com/orqella/orqella#install">Quick start</a> ·
  <a href="https://github.com/orqella/orqella#modules">Modules</a> ·
  <a href="https://github.com/orqella/orqella#desktop-client">Desktop client</a> ·
  <a href="https://orqella.io/docs/">Documentation</a>
</p>

![The Feed page showing ranked items, channels, sources, and article thumbnails](docs/screenshot.png)

A local-first reader and personal recommender for public feeds, APIs, and
community sources. Feed keeps everything in one SQLite file, ranks it for one
person, and never asks for an account or sends behavioral data anywhere.

## What it does

- **Reads public protocols.** RSS, Atom, JSON Feed, public JSON APIs,
  federated timelines and communities, research catalogs, release feeds,
  channel feeds, and public gallery or listing APIs.
- **Adds sources without a rebuild.** A declarative JSON source maps any
  documented public endpoint into Feed's item model. An RSS feed remains the
  universal fallback.
- **Keeps one portable store.** `data/feed.db` contains sources, items,
  channels, reading state, and learned weights. SQLite WAL and FTS5 are bundled
  into the sidecar; there is no database service. A configurable database size
  limit prunes the oldest unsaved items when needed.
- **Keeps actions at the item.** Right-click or long-press an item for save,
  hide, feedback, reader mode, ranking explanation, or the original page. The
  reader puts source and tags in a small collapsed footer so the body gets the
  space.
- **Separates views from organization.** Channels combine source membership
  with labels, tags, keywords, authors, domains, languages, media-only filters,
  and maximum age. Nested source folders keep the rail navigable without
  changing item membership. Built-ins cover a ranked feed, the last 24 hours,
  everything, and saved items.
- **Explains its ranking.** Freshness, engagement, channel fit, affinity, and
  seen/read penalties are broken down in **Why this?**. An optional local
  logistic layer learns from saves, hides, more/less-like, and dwell. Read
  state is tracked only as an internal ranking signal; there are no unread
  counts or mailbox-style bulk actions.
- **Reads the article when asked.** Reader mode extracts the page through the
  SSRF-safe client and sanitizes it. Remote images and thumbnails are fetched
  and cached by the sidecar, never by the browser.
- **Moves configuration between installs.** Export selected feeds or whole
  channels to JSON, optionally downloading the file, then preview a config
  from a file or URL and import only the feeds and channels you choose.
- **Stays useful offline.** The page has clear loading, empty, error, and
  sidecar-stopped states. Search and cached items keep working while upstream
  sources are unavailable.

## Protocols and source families

| Family | What Feed can read |
| --- | --- |
| Syndicated feeds | RSS, Atom, and JSON Feed; OPML import/export |
| Public JSON APIs | Documented GET endpoints via a declarative field mapping |
| Community listings | Public community and link-aggregation APIs |
| Federated social | Public timelines, hashtags, communities, and author feeds |
| Research catalogs | Paper, model, dataset, and project metadata APIs |
| Releases and changelogs | Public Atom release, tag, and commit feeds |
| Channel and video feeds | Public channel and creator feeds |
| Game and app news | Public app-news endpoints |
| Image and model galleries | Public gallery APIs with content-aware thumbnails |

The built-in adapters are anonymous-first. A source can be tested before it is
saved, paused without deleting its items, hidden as a whole, placed in a nested
folder, moved between folders, duplicated into a new prefilled source, or
refreshed individually from its context menu. The same menu can pause or resume
scheduled refresh for that source only. Requests to the same site are spaced automatically across
sources, so adding many channels from one service does not create a burst.
Hidden sources, hidden custom channels, and hidden-source content can be
revealed temporarily with **Show hidden sources, channels, and their items**;
individually hidden items stay hidden.

For the per-endpoint research notes, quotas, and caveats, see
[`docs/SOURCES.md`](docs/SOURCES.md). For the JSON mapping format, see
[`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md).

## Channels, ranking, and learning

A channel is a saved view, not a folder. The built-ins are **For You**,
**Today**, **All**, and **Saved**. User channels add source membership and any
combination of labels, include/exclude tags and keywords, authors, domains,
languages, media-only, and maximum age. A custom channel can be hidden from
the rail without deleting its rules or membership. Right-click or long-press a
source to add it to a channel; the page switches to that channel and refreshes
it. The Sources rail starts collapsed and expands into the folder tree.

For You and channels with the **Recommended** sort use a local score:
freshness, engagement, channel fit, source/kind/tag/author/domain affinity, and
seen/read penalties. The first 100 positions are diversified with per-source,
per-author, and per-domain caps plus exploration slots.

A local logistic layer learns feature weights from saves, hides,
more/less-like, and decisive dwell. It also keeps a decaying affinity snapshot
from opens and dwell. Influence ramps up over the first 50 learned
interactions, weights decay over 180 days, and **Sources → Reset learned
ranking** clears the weights and interaction history. The model lives in the
same SQLite file; there is no text model, embedding, or remote service.

## Install

```bash
orqella module install https://github.com/orqella/orqella-feed
```

Open **Feed** from the Orqella app launcher. The module requests `backend` and
`storage`; approve `backend` in **Settings → Modules → Feed** if it is pending.

From a checkout:

```bash
orqella module dev ./feed
```

Release artifacts, signing, and the clean-machine checklist are in
[`docs/RELEASE.md`](docs/RELEASE.md). The current sidecar is Rust and ships as a
single binary; no runtime toolchain is required.

## First run

1. Open **Sources → Add source**.
2. Pick a source family, use a preset, or paste a feed/API URL.
3. Use **Test** to fetch one page without saving, then save.
4. Switch between **For You**, **Today**, **All**, **Saved**, or a custom
   channel.
5. Open an item to read it; **Reader mode** extracts the original page and
   **Why this?** shows the ranking explanation.

Nothing is fetched until you add a source. The page remains usable when the
sidecar is stopped.

## Privacy and storage

- No Feed account, cloud service, analytics, or telemetry.
- All outbound requests use one SSRF-safe client: http/https only, private and
  loopback address rejection, redirect re-checks, timeouts, and size caps.
- Feed HTML and Markdown are sanitized before they reach the page.
- Reader mode fetches the original article only when you click it; the page
  says that the source host sees the request.
- Remote images and thumbnails are opt-in. When enabled, the sidecar fetches
  them through the same safe client and serves them through Orqella's
  module-scoped media route. 
- `data/feed.db` is not encrypted. Use full-disk encryption if reading history
  matters. The sidecar reads only its module directory and network access.

## Maintenance

- **Sources → Maintenance → Create backup** runs SQLite `VACUUM INTO` under
  `data/backups/`; the 20 newest backups are kept.
- The rail's **Auto: on/off** control pauses or resumes scheduled refreshes;
  manual refresh and backfill remain available.
- Prune removes items past the configured retention period. A database size
  limit (MB) additionally removes the oldest unsaved items when the file grows
  too large. Saved items are never removed; if saved items alone exceed the
  limit, Feed warns instead of deleting them. Hidden items are not exempt.
- Config export/import moves feeds, channels, filters, membership, and folders
  between installs as JSON. Approve the module's **Downloads** permission to
  save the export file from the dialog. Config JSON can contain API keys stored
  in custom source URLs; treat exported files as secrets.
- Restore by stopping the module, replacing `data/feed.db` with a backup, and
  starting it again. Sources, channels, reading state, and learned weights
  travel with the file.

## Development

```bash
./scripts/build-backend.sh
./scripts/dev-server.sh --refresh
./scripts/check.sh
```

`dev-server.sh` runs a second sidecar against a disposable copy of the live
database, with scheduler and maintenance disabled. The live module is not
touched.

Useful commands:

```bash
orqella module check .
FEED_DATA_DIR=data backend/bin/feed-server eval
```

## Documentation

- [`docs/DESIGN.md`](docs/DESIGN.md) — architecture, data model, ingestion,
  ranking, API, UI, security, portability, and open questions.
- [`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md) — add a public JSON API
  source by configuration.
- [`docs/SOURCES.md`](docs/SOURCES.md) — per-source protocol notes and caveats.
- [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) — milestones and
  acceptance criteria.
- [`docs/RELEASE.md`](docs/RELEASE.md) — artifacts, signing, install, and
  backup/restore.
- [`CHANGELOG.md`](CHANGELOG.md) — release history.
- [`AGENTS.md`](AGENTS.md) — repository conventions for agents.

## License

MIT. See [`LICENSE`](LICENSE).
