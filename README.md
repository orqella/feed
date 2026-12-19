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

![The Feed page showing nested source folders, image-rich federated science posts, and the reader open on NASA Roman telescope images](docs/readme_screenshot.png)

A local-first reader and personal recommender for public feeds, APIs, and
community sources. Feed keeps everything in one SQLite file, ranks it for one
person, and never asks for an account or sends behavioral data anywhere.

## What it does

- **Reads public protocols.** RSS, Atom, JSON Feed, public JSON APIs,
  federated timelines and communities, research catalogs, release feeds,
  channel feeds, and public gallery or listing APIs.
- **Wanders outside subscriptions.** The **Wander** source samples random
  items from indie blogs, Wikipedia, Hacker News, and Wiby's old-web index.
  The sites are not added to the rail as sources, and each deck can drive a
  channel view.
- **Adds sources without a rebuild.** Every source runs through one declarative
  pipeline engine. The source editor is a full-height, schema-driven pipeline
  editor: load an example such as RSS, JSON, Hacker News, Steam, YouTube,
  Bluesky, Lemmy, or Wander, then edit every step, mapping, condition,
  pagination mode, and limit with guided controls. Existing sources were
  converted to pipelines in a one-time local migration.
- **Keeps one portable store.** `data/feed.db` contains sources, items,
  channels, reading state, and learned weights. SQLite WAL and FTS5 are bundled
  into the sidecar; there is no database service. A configurable database size
  limit prunes the oldest unsaved items when needed.
- **Keeps retention tunable per source.** A source can override the module
  retention window, so a high-volume feed and a long-lived archive can coexist.
  Saved items are never pruned.
- **Keeps actions at the item.** Right-click or long-press an item for save,
  hide, feedback, reader mode, or the original page. The reader puts source and
  tags in a small collapsed footer so the body gets the space.
- **Keeps keyboard flow.** Up/Down or `j`/`k` move through the feed, Space
  toggles the reader, and Enter or `o` opens the original page. Arrows update
  an open reader without launching external pages.
- **Keeps loading.** **Load more** pages through local items first. When the
  local cursor is exhausted it fetches another page from the sources behind the
  current channel, appends the new items below the previous bottom, and
  reveals them without jumping back to the top. Backfill-capable pipelines fetch
  older pages; other pipelines refresh their current window. The button appears
  when the list is near its bottom.
- **Separates views from organization.** Channels combine source membership
  with labels, source folders and their subfolders, tags, keywords, authors,
  domains, languages, media-only filters, and maximum age. Channels can define
  named **view filters** that appear as toggle chips, so one channel can cover
  All, Clips, Music, News, Indie, or any other slice without duplicating
  channels. Nested source folders keep the rail navigable without changing
  item membership. Built-ins cover a ranked feed, the last 24 hours,
  everything, and saved items.
- **Ranks locally, not by engagement.** Freshness, channel fit, local affinity,
  and optional semantic similarity form the score. Saves, More like this, and
  opening the original page are strong signals; long dwell is a weak positive;
  hides only control visibility. Read state is tracked only as an internal
  ranking signal; there are no unread counts or mailbox-style bulk actions.
- **Finds related reading on-device.** An optional ~30 MB static embedding
  model is cached under `data/models/`. It powers a semantic ranking feature
  and a **Related** list in the reader. Item text never leaves the machine and
  no model service is called.
- **Reads the article when asked.** Reader mode extracts the page through the
  SSRF-safe client and sanitizes it. Remote images and thumbnails are fetched
  and cached by the sidecar, never by the browser.
- **Supports reusable authenticated connections.** Store a bearer token, API
  key, Basic login, Twitch app Client ID/Secret, or YouTube Data API key in
  Sources → Connections. Pipeline auth steps reference a connection id and can
  override its header/query injection. Secrets and cached tokens stay in
  `feed.db`; no secret is written to source configs or returned by the API.
- **Moves configuration between installs.** Export selected feeds or whole
  channels to JSON, optionally downloading the file, then preview a config
  from a file or URL and import only the feeds and channels you choose.
- **Stays useful offline.** The page has clear loading, empty, error, and
  sidecar-stopped states. Search and cached items keep working while upstream
  sources are unavailable.

## Protocols and source families

> [!NOTE]
> The source confiugration is very generalized, and meant to be complex for a human, but easy for an AI to figure out. Skills and MCP servers are provided. Ask your agent to represent a particular stream of information from a particular source in your feed. Please be aware of/respect te TOS of that source and design your stream to fetch politely.

| Family | What Feed can read |
| --- | --- |
| Syndicated feeds | RSS, Atom, and JSON Feed; OPML import/export |
| Public JSON APIs | Documented GET endpoints via a declarative field mapping |
| Community listings | Public community and link-aggregation APIs |
| Federated social | Public timelines, hashtags, communities, and author feeds |
| Research catalogs | Paper, model, dataset, and project metadata APIs |
| Releases and changelogs | Public Atom release, tag, and commit feeds |
| Channel and video feeds | Public channel/creator feeds; live and VOD feeds with a local app connection |
| Media catalogs | New catalog entries with external links and backfill through older additions |
| Game and app news | Public app-news endpoints |
| Discovery samplers | Random draws from indie blog feeds, encyclopedia summaries, link lists, and an old-web index |
| Image and model galleries | Public gallery APIs with content-aware thumbnails |

The built-in pipeline templates are anonymous-first. A source can be tested before it is
saved, paused without deleting its items, hidden as a whole, placed in a nested
folder, moved between folders, duplicated into a new prefilled source, or
refreshed individually from its context menu. The same menu can pause or resume
scheduled refresh for that source only. Requests to the same site are spaced automatically across
sources, so adding many channels from one service does not create a burst.

For the generic source-setup workflow, research checklist, JSON mapping
format, auth rules, and rate-limit guidance, see
[`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md).

## Channels, ranking, and learning

Feed shows the first **For You** stories as soon as they’re ranked. On large
libraries, counts may briefly show a dash while they load in the background.
You can open stories or switch channels during that time.

A channel is a saved view, not a folder. **For You** and **Today** are built-in;
**Saved** is a built-in shortcut above the Sources rail. **All** is seeded as a
normal editable channel with every enabled source. User channels add source
membership and any
combination of labels, source folders (including subfolders), include/exclude
tags and keywords, authors, domains, languages, media-only, and maximum age. A custom channel can be hidden from
the rail without deleting its rules or membership. Right-click or long-press a
source to add it to a channel; the page switches to that channel and refreshes
it. The Sources rail starts collapsed and expands into the folder tree.

For You and channels with the **Recommended** sort use a local score:
freshness, channel fit, source/kind/tag/author/domain affinity, optional
semantic similarity, and seen/read penalties. External engagement is only a
small prior. The first 100 positions are diversified with per-source,
per-author, per-domain, and semantic-cluster caps plus exploration slots.

A local logistic layer learns from saves, More like this, opening the original
page, less-like, and long dwell (20 seconds or more). Explicit positive and
negative actions train pairwise when both sides are available; otherwise they
fall back to pointwise updates. Hiding an item only removes it from view; it
does not train the ranker. The layer also keeps a decaying affinity snapshot
from opens and long dwell. Influence ramps up over the first 50 learned
interactions, weights decay over 180 days, and **Sources → Reset learned
ranking** clears the weights and interaction history.

When **Semantic embeddings and related items** is enabled in module settings,
Feed downloads a pinned static embedding model once, stores vectors in
`feed.db`, and computes local semantic clusters. The same vectors power the
reader's **Related** list. There is no text-generation model and no remote
service.

## Install

```bash
orqella module install https://github.com/orqella/feed
```

Open **Feed** from the Orqella app launcher. The module requests `backend`,
`storage`, `downloads`, `mcp`, and `agent`; approve `backend` and, when
prompted, `downloads` (config-file export), `mcp` (agent tools), and `agent`
(the **Ask AI** source/channel assistant) in **Settings → Modules → Feed**.

From a checkout:

```bash
orqella module dev ./feed
```

Release artifacts, ML-DSA-65 signing, and the clean-machine checklist are in
[`docs/RELEASE.md`](docs/RELEASE.md). The current sidecar is Rust and ships as a
single binary; no runtime toolchain is required.

## First run

1. Open **Sources + → New source** (or **Import config…**).
2. Load an example, or build the pipeline directly. Add HTTP, feed, hydrate,
   resolve, transform, filter, map, fallback, and sample steps from the outline.
3. Use **Validate** to check the pipeline and **Trace** to inspect a bounded
   sample. Then save.
4. Optional: use **New folder** in the same menu to group sources in the
   rail. The source editor also chooses a folder.
5. Switch between **For You**, **Today**, the seeded **All** channel, **Saved**,
   or a custom channel. Channels are saved views; their editor chooses source
   membership and filters. All can be customized or deleted like any channel.
6. Open an item to read it. Link-only items open their original page directly;
   right-click or long-press items for save, hide, feedback, reader mode, the
   original page, or copying the link. If your browser blocks automatic
   copying, touch and hold the selected link and choose **Copy**.

Nothing is fetched until you add a source. The page remains usable when the
sidecar is stopped.

## Try the starter config

[`examples/feed-config-starter.json`](examples/feed-config-starter.json) is a
ready-to-import config with three public RSS feeds, nested `Starter` folders,
and two channels. It contains no credentials.

1. Open Feed.
2. Click the gear button in the rail footer.
3. Choose **Import config…**.
4. Load the example file, or paste a direct URL to the raw JSON.
5. Leave **Select all** checked, or choose individual feeds and channels.
6. Choose **Import selected**.

Feed recreates the folder tree, feeds, and channels. Items appear after the
feeds refresh; **Refresh** fetches immediately. The example README explains the
feed, folder, label, and channel parts:
[`examples/README.md`](examples/README.md).

## Agent setup with MCP

Feed contributes six tools to Orqella's MCP gateway, so a coding agent can set
up feeds and channels without driving the UI:

- `module.feed.state` — sources, channels, and folders without source secrets.
- `module.feed.catalog` — pipeline editor schema, example pipelines, and channel filter shape.
- `module.feed.create_source` — create a source from a full pipeline or template config.
- `module.feed.create_channel` — create a saved channel view.
- `module.feed.add_sources_to_channel` — add existing sources to an explicit
  channel.
- `module.feed.create_folder` — create a top-level or nested source folder.

Read-only tools appear in the default `read` MCP profile. Creation tools are
mutating and require the `dev` profile:

```bash
orqella mcp --profile dev
```

Approve the module's `mcp` permission and keep its `backend` sidecar running.
For the **Ask AI** source/channel assistant, also approve `agent` and use an
agent configured with Orqella's MCP `dev` profile for the mutating Feed tools.
Then try prompts such as:

- "Use the Feed catalog and create an RSS source for this URL in a Tech
  folder."
- "List my Feed channels and create a Research channel with the sources whose
  names contain arXiv or Hugging Face."
- "Add the source named Rust Blog to my Rust channel."

`state` deliberately omits source configuration because custom JSON/API URLs
can contain credentials. The agent can create new sources from the catalog and
ask you for any private URL or token.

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
  matters. Connections for authenticated sources are stored there in plaintext;
  treat backups and exports as secrets. The sidecar reads only its
  module directory and network access.

## Maintenance

- **Sources → Maintenance → Create backup** runs SQLite `VACUUM INTO` under
  `data/backups/`; the 20 newest backups are kept.
- The rail's **Auto: on/off** control pauses or resumes scheduled refreshes;
  manual refresh and backfill remain available.
- Prune removes items past their source's retention limit: the module default,
  unless the source has its own override. Items fetched in the last 24 hours
  are kept for at least a day, even if their published date is older. A
  database size limit (MB) independently removes the oldest unsaved items when
  the file grows too large; size pressure bypasses the one-day grace. Saved
  items are never removed; if saved items alone exceed the limit, Feed warns
  instead of deleting them. Hidden items are not exempt.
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

- [`examples/feed-config-starter.json`](examples/feed-config-starter.json) —
  ready-to-import starter config; see the walkthrough above.
- [`docs/DESIGN.md`](docs/DESIGN.md) — architecture, data model, ingestion,
  ranking, API, UI, security, portability, and open questions.
- [`docs/CUSTOM_SOURCES.md`](docs/CUSTOM_SOURCES.md) — research and configure
  public sources, including the generic JSON API mapping.
- [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) — milestones and
  acceptance criteria.
- [`docs/RELEASE.md`](docs/RELEASE.md) — artifacts, signing, install, and
  backup/restore.
- [`CHANGELOG.md`](CHANGELOG.md) — release history.
- [`AGENTS.md`](AGENTS.md) — repository conventions for agents.

## License

MIT. See [`LICENSE`](LICENSE).
