# Changelog

Feed uses semantic-ish versions while it is in the pre-1.0 module phase.

## 0.31.5

- Subscribe from a feed URL or try the offline example before connecting a
  source. A failed refresh now has a separate message from an empty inbox.

## 0.31.4 — 2026-12-19

- Feed now uses the ML-DSA-65 module publisher. Install Core 0.26.0
  first, then verify the new publisher and review permissions.

## 0.31.3 — 2026-12-18

- **Copy link** now falls back to copying selected text in sandboxed web apps.
  If the browser blocks both methods, the link stays selected for manual copy.

## 0.31.2 — 2026-12-13

- **For You** and the Overview card now show stories while library totals
  load in the background. Open a story or switch channels without waiting
  for counts to finish.
- Speed up local ranking on large libraries by looking up recent items and
  their embeddings in feed order. The ranking rules are unchanged.
- Calculate total and unread counts together, and keep counts for hidden
  sources separate from the default view.

On the first start after updating, Feed builds a local database index.
No new permissions are required.

## 0.31.1 — 2026-12-13

- Add **Copy link** to the feed item menu (right-click, long-press, or
  Shift+F10), including the reader pane. It copies the same safe original URL
  that **Open original** opens and confirms with a toast; it is disabled for
  items without an external link.

## 0.31.0 — 2026-12-11

- Replace the hardcoded Twitch/YouTube credential providers with reusable
  connections: bearer token, API key, Basic auth, Twitch app token, or YouTube
  API key. Pipeline auth steps reference a connection id and may override the
  header/query injection. Existing Twitch and YouTube connections migrate in
  place.
- Replace the connector/recipe system with one declarative **pipeline**
  source engine. Templates such as RSS, JSON, Hacker News, Steam, YouTube,
  Bluesky, Lemmy, and Wander now build the same fixed-step pipeline document.
- Add pipeline steps for HTTP/feed reads, bounded hydration, resolution,
  transforms, filters, mapping, fallbacks, and deterministic sampling.
- Run a one-time local database migration: every source becomes `kind =
  pipeline`, its old config is replaced by a validated pipeline document, and
  stale cursor, validator, and error state is reset. Back up `feed.db` first;
  there is no down-migration.
- Remove the per-site adapters, recipes, and the hand-maintained source-kind
  catalog. The pipeline adapter and RSS feed parser are the only ingestion
  engines.
- Source exports/imports now use pipeline configs. Old per-kind exports are
  rejected.
- Replace the add-source modal with a full-height, schema-driven pipeline
  editor. The connector picker, presets, and per-template forms are gone.
- Add guided controls for every pipeline surface: steps, references, JSON
  trees, conditions, mappings, media filters, language detection, auth,
  fallback branches, all pagination modes, backfill, limits, and output.
- Add complete example pipelines, draft recovery, JSON import/export, inline
  validation, and bounded trace previews that can insert output paths.
- Add `GET /api/v1/pipeline/editor-schema`; validation now returns structured
  errors. `/api/v1/meta` and the MCP catalog expose `pipeline_examples` instead
  of source kinds, presets, or examples.
- Fix Mastodon author pipelines to use the resolved account id and accept
  either `channelId` or `externalId` when resolving a YouTube handle.
- Config export/import carries the complete pipeline document plus template,
  params, source metadata, retention, folder paths, channel filters, views,
  and membership. A full 9-step pipeline round-trip is covered by a regression
  test.
- The MCP catalog now returns the full editor schema, a pipeline contract and
  workflow, and complete example pipelines, so an agent can compose a source
  without guessing. Source tool responses include template, content mode, and
  backfill capability.

## 0.30.0

- Introduce **connectors and recipes**. A source is now a recipe over a
  connector. The add-source dialog starts from clickable examples, while the
  connector selector and its generated fields keep the lower-level request
  settings available.
- Move GitHub, arXiv, and Lobsters onto the generic feed and HTTP/JSON
  connectors. Their source fields are unchanged, so existing sources, reading
  state, and retention settings continue to work without a database migration.
- Extend JSON recipes with URL fallbacks, author URL templates, and default
  languages.
- Space now toggles the reader. Enter and `o` open the original page.
- Replace the rail-footer **Sources** button with a compact gear button for
  module configuration.

## 0.29.0

- Add Up/Down arrow navigation. Arrows move the active item; with the reader
  open they update the pane without opening external pages.
- Enter now toggles the reader for the active or selected item. `o` still opens
  the item through the normal click path.
- Closing the reader preserves the active item so it can be reopened with Enter.

## 0.28.0

- Add an optional per-source retention override. Leave it blank to use the
  module default, or set 1–3,650 days for that source. Saved items and the
  one-day fetch grace are unchanged.
- Expose the override in the source editor, sources API, MCP source creation,
  and config export/import.

## 0.27.1

- Replace the per-provider source catalog with a generic source setup guide
  covering source research, the JSON mapping, auth, rate limits, and
  troubleshooting.
- Use neutral labels for model-gallery and maturity options. Existing source
  kinds and configuration keys are unchanged.

## 0.27.0

- Add the **AniList** source kind for new anime entries, with format, country,
  and maturity filters.
- Detect new entries with an AniList ID high-water mark, then backfill older
  ID pages through **Load more** / **Older**. New entries use fetch time;
  backfilled entries use their start date for chronological display.
- Show a **MyAnimeList** link in the reader when the entry has an `idMal`.
- Deduplicate by AniList ID and group with other sources through the MAL URL.

## 0.26.3

- Fix link-only item clicks being blocked as popups after the detail request.
  Item summaries now expose `has_reader_content`, so link-only items open
  directly from the original click. This restores Hacker News, Lobsters, and
  description-less video items opening on the provider.

## 0.26.2

- Link-only items now open the original page directly instead of an empty
  reader pane. This includes items with no readable text and no displayable
  media, plus YouTube and Twitch videos whose only media is a poster frame.
  The item menu's **Reader mode** still forces the pane for an explicit
  extraction attempt.

## 0.26.1

- Retention now keeps any unsaved item fetched in the last 24 hours, even when
  its published date is older than the retention window. This gives re-fetched
  history at least one day and prevents old YouTube videos from being pruned in
  the same maintenance pass that fetched them.
- Database-size pruning is unchanged: emergency deletions still remove the
  oldest unsaved items when the file exceeds its configured limit.

## 0.26.0

- Add an optional **YouTube** connection: paste a YouTube Data API v3 key in
  Sources → Connections. YouTube sources use it automatically, fetch the
  uploads playlist in pages of up to 50, and backfill older videos through
  **Load more** / **Older**.
- Keep the anonymous path: without a YouTube connection, sources read the
  public channel feed and its latest 15 videos.
- Reuse the RSS `yt:video:{id}` external id in API mode so adding a key
  upgrades existing items instead of duplicating them.
- Validate YouTube keys with a lightweight Data API request, and show the
  provider-specific fields in the connection dialog.

## 0.25.0

- **Load more** now falls back to fetching when the local cursor is exhausted.
  For a channel or source view it selects up to three enabled sources that
  belong to the visible scope, least recently fetched first.
- Kinds with real backfill fetch an older page; other kinds refresh their
  current window. Wander therefore draws a fresh random batch on demand.
- Fetched items are appended below the previous bottom and revealed in place,
  instead of reloading the channel at the top.
- **Load more** is revealed near the bottom of the list, or immediately when
  the list is short enough not to scroll.
- Source selection respects channel labels, source folders and views, explicit
  source membership, and the hidden-sources visibility toggle.
- Explain the YouTube 15-video limit in the fetch result; the public channel
  feed has no older pages.

## 0.24.1

- Remove the virtual `all` channel from `/api/v1/channels`. The seeded
  editable **All** channel is now the only All in channel lists, so API and
  MCP clients cannot select a read-only duplicate. `channel=all` remains a
  legacy route for source views.

## 0.24.0

- Add the **Wander** source kind. One source samples random items from
  selected decks: indie blogs, Wikipedia curiosities, Hacker News, and Wiby's
  old-web search. Each deck contributes `samples` draws per refresh.
- Tag every Wander item with `wander` and `wander-<deck>` so channels can
  define per-deck views without adding the sampled sites as sources.
- Add multi-checkbox source fields for deck selection, plus Wander presets for
  mixed, indie web, curiosities, and tech sampling.
- Keep deck failures isolated: a broken deck becomes a warning while the other
  selected decks still populate the source.

## 0.23.1

- Move **Saved** out of the scrollable channel list and place it directly above
  the Sources section, so it stays visible whether Sources is open or closed.
- Seed **All** as an ordinary channel with every enabled source instead of a
  virtual built-in. It can be renamed, filtered, reordered, or deleted; deleting
  it is remembered and it is not recreated on restart.
- Give **For You** and **Today** a small accent dot so the built-in views read
  differently from custom channels.
- Remove the HIDDEN badge from shown hidden sources, folders, and channels in
  the rail. Hidden folder branches are now greyed like hidden sources.
- No database schema migration; a one-time metadata marker seeds All.

## 0.23.0

- Add a **Source folders** rule to channel filters. A channel can match one or
  more source folders and automatically includes their subfolders. Folder
  rules are combined with labels and the existing item-level rules.
- Channel **view filters** can use the same folder rule, so one channel can
  switch between two folder branches without duplicating the channel.
- Config export/import preserves channel folder rules as folder paths so they
  survive a move between installs.

## 0.22.1

- Add a Mastodon **Author** source mode. Feed resolves an account handle,
  `user@instance`, or profile URL, then follows that account's public posts
  with replies and boosts excluded. Fixes following a single account, which
  the Mastodon adapter previously could not express.

## 0.22.0

- Add **Ask AI to add sources or channels** to the Sources and data pane. It
  starts Orqella's default configured agent with the user's request plus a
  compact Feed context and instructions to call `module_feed_state` and
  `module_feed_catalog` before using the mutating MCP tools.
- Add the `agent` module permission. The assistant uses the separate
  host-approved `agent` grant; source configs and secrets are never
  copied into the prompt.
- Show agent status and a bounded log while it runs, then refresh sources,
  channels, and items when it finishes.
- No database changes.

## 0.21.1

- Put **Open original page** in the reader header for every item with a safe
  URL, not only items with no loadable content. Using it records the strong
  `open_original` signal.
- Turn **Related** into a collapsed disclosure directly above **Source & tags**
  so the article keeps the reader space by default.
- No backend or database changes.

## 0.21.0

- Add optional **local semantic embeddings** using a pinned
  `model2vec-rs` static model (`minishlab/potion-base-8M`, 256 dimensions).
  The ~30 MB model is downloaded once into `data/models/`, checksum-verified,
  and never sends item text to a remote service. A background worker embeds
  recent items and stores normalized vectors in `feed.db`.
- Add **semantic similarity** to the ranking score and semantic **Related**
  items in the reader from nearest-neighbour vectors. Semantic clusters cap
  repeated topics and guide exploration slots.
- Add **pairwise explicit learning**: when a save, More-like, or Open-original
  positive has a recent explicit negative (or the reverse), the local model is
  updated pairwise instead of pointwise. Long dwell remains a weak pointwise
  positive; hides and short dwell stay out of training.
- Remove the **Why this?** panel, item-menu action, and HTTP endpoint. The
  reader now shows **Related** instead.
- Add the **Semantic embeddings and related items** module setting, semantic
  indexing status, and a new `embeddings` / `embedding_clusters` migration.
- Raise the Rust minimum to 1.88 for the embedding runtime.
- No destructive data migration.

## 0.20.0

- Simplify the learning policy around user agency. **Save**, **More like
  this**, and **Open original** are strong positives; **Less like this** and
  **unsave** are negatives. A long dwell of 20 seconds or more is a weak
  positive; short dwells and reader opens are neutral.
- Stop training the ranker on **hide/unhide**. Hiding remains a visibility
  control and does not affect affinity or learned weights.
- Add the `open_original` interaction kind from the item menu and the reader's
  **Open original page** button.
- Reduce external engagement from 0.20 to 0.10 in the hand-tuned score and
  raise local tag/author/domain and source/kind affinity to 0.15 each, so local
  choices outweigh typical social engagement signals.
- Update offline replay labels, the **Why this?** and About copy, README, and
  design notes to match the new policy.
- No database migration.

## 0.19.2

- Add an **English-only** option to Steam sources. The Steam API has no
  language parameter, so Feed strips markup, detects each item's language, and
  keeps only reliably English items when enabled. Existing Steam sources
  default to `all` languages.

## 0.19.1

- Let a single reader image use the full reader width instead of one column of
  the two-column media grid. Multiple images keep the grid.
- Replace the README screenshot with a source view that shows nested folders,
  image-rich federated science posts, and the reader open on NASA's Roman
  telescope images.
- No database migration or user-visible data change.

## 0.19.0

- Turn the lower **Sources and data** sections into collapsible disclosures.
  Sources and folders stay open; Connections, Channels, Hidden items, Feed
  config, OPML, Maintenance, and How it works open on demand and keep their
  state while the pane is alive. A sticky Settings bar keeps the close control
  reachable while scrolling.
- Split **Feed config file (JSON)** from **OPML subscriptions**. The config
  section explains that JSON carries sources, channels, base filters, named
  view filters, and folders; OPML is explicitly RSS/Atom subscriptions only.
- Show named view-filter counts in channel export and import previews.
  Config transfer already carried `views`; tests now cover every base channel
  filter field and every named view-filter field through an export/import round
  trip.
- Use themed colors, spacing, and font size for the channel view-filter chips.
  They no longer fall back to the browser's white button background with grey
  text, and they follow the active Orqella theme.
- No database migration or user-visible data change.

## 0.18.0

- Open **Sources and data** as a reader pane instead of a wide modal. The pane
  uses the existing reader splitter and full-screen mobile sheet, keeps its
  scroll position, and returns focus to the control that opened it.
- Replace the flat source list and separate folder list with one collapsible
  **source tree**. Folders, nested folders, and their sources are shown
  together like the rail, including hidden sources with a `hidden` badge.
  Folders start collapsed and a single **Expand all / Collapse all** control
  switches the whole tree.
- Add **Edit**, **Fetch older items**, **Duplicate**, and **Delete** to the
  source actions menu, and use a compact per-row actions menu in the manager.
  Source and folder editor dialogs now open over the pane and return to it
  after saving.
- Rename the empty-state **Import OPML** action to **Manage sources**, matching
  what it actually opens.
- No database migration or user-visible data change.

## 0.17.0

- Remove the click-to-load **YouTube and Twitch players** added in 0.16.0.
  Video items again open the provider page, and the reader loads no third-party
  frames or scripts. Provider connections and Twitch sources are unchanged.
- Remove `frame_origins` from the module manifest. This returns Feed to the
  same-origin module sandbox and restores the page in Orqella Android embedded
  Tailscale mode. A per-module-origin proxy handshake for mobile is deferred;
  see Orqella ADR 0008, "Mobile module-origin proxy handshake" (proposed,
  unimplemented).
- No database migration or user-visible data change.

## 0.16.0

- Add click-to-load **YouTube and Twitch players** in the reader. The module
  declares `frame_origins` so the Orqella daemon can allow the exact embed
  origins in the module CSP; iframes are created only after the user clicks,
  and the external link stays available. Twitch live items embed the channel;
  VODs embed the video with the current module host as `parent`. Removed again
  in 0.17.0; see the mobile handshake note there.
- Require Orqella core 0.15.0 or newer for embedded players. Older daemons
  still show the items and external links but block the frames.

## 0.15.0

- Add a generalized local **provider-connection store** and token cache for
  authenticated sources: `provider_credentials`, `provider_tokens`,
  `/api/v1/credentials`, and a shared `AuthManager`. Secrets stay in `feed.db`
  (plaintext), are never returned by the API, and a connection cannot be
  deleted while sources still reference it.
- Add the **Twitch** source kind using a Twitch app Client ID/Secret. Each
  source fetches one channel's live stream and/or VODs through the Helix API;
  the app token is cached and refreshed locally. The source config holds only
  `credential_id`, `channel`, and `content`; secrets never appear in source
  configs, exports, or the MCP catalog.
- Add **Sources → Connections** for adding, testing, and deleting provider
  connections, and a credential picker in the source editor.
- Video playback remains external. The Orqella module shell CSP sets
  `frame-src 'self'`, so YouTube and Twitch iframes are blocked; items open
  the provider page instead.

## 0.14.0

- Add **channel view filters**: named filter presets configured inside a
  channel and shown as toggle chips while viewing it. Each preset can require
  or exclude source labels and add the same item-level rules as a channel
  (tags, keywords, authors, domains, languages, media, max age). Views are
  ANDed with the channel's base filter and never change source membership.
- Persist views in `channels.views_json`, expose them through `/api/v1/items`
  and `/api/v1/items/:id/why` with a `view` parameter, include them in config
  export/import, and expose them in the MCP channel-creation schema.
- Make folders hideable from their editor, context menu, or manager. Hidden
  folders use the same visibility toggle as sources/channels; folder branches
  whose sources are all hidden still disappear, while truly empty folders stay
  visible.
- Add a persisted draggable splitter for the left navigation rail, including
  keyboard resizing, so deep folder trees have room.
- Add a local hidden VTuber setup: nested folders, a curated agency/talent/
  indie/clip/news/community source roster, and one hidden `VTuber` channel with
  Debuts, Streams, Music, Clips, News, Indie, Community, JP, and Global views.

## 0.13.0

- Add `examples/feed-config-starter.json` and an example walkthrough: three
  public RSS feeds, nested starter folders, and two channels.
- Add module-contributed MCP tools for Feed: `state`, `catalog`,
  `create_source`, `create_channel`, `add_sources_to_channel`, and
  `create_folder`. State omits source configs so credentials are not exposed;
  creation tools are mutating and require the `dev` MCP profile.
- Add the Orqella `mcp` permission and document setup, prompts, and schemas.

## 0.12.2

- Replace the "no readable content" reader sentence with an **Open original
  page** button whenever the item has a safe URL. The same fallback applies in
  reader mode.

## 0.12.1

- Remove the redundant **Add sources…** item from the channel context menu.
  **Configure…** already opens the same channel editor and source picker. The
  empty-channel **Add sources** shortcut remains.

## 0.12.0

- Add a right-click/long-press menu to folder rows with **Rename** and
  **Delete**.
- Folder deletion explains the default (sources and subfolders move up one
  level) and offers an unchecked **Also delete all configured sources** choice.
  The option removes every source in the folder and its subfolders, including
  items and saved state; the confirmation stays in the in-page dialog.
- Add **Pause refresh / Resume refresh** to the source context menu. It toggles
  only that source's scheduled polling; manual refresh and backfill still work.

## 0.11.2

- Add **Move to folder** to the source context menu. It lists nested folders
  with indentation and a **Top level** choice, expands the destination path,
  and updates the source immediately.

## 0.11.1

- Prevent mobile long-press from selecting button and feed-item text or
  showing the native touch callout. Reader content and form fields remain
  selectable.

## 0.11.0

- Put every reader action into a right-click/long-press menu on feed items:
  Save/Unsave, Hide, More/Less like this, Why this?, Reader mode/Feed view,
  and Open original. The reader header is now just the title and close button;
  source, metadata, and tags live in a collapsed **Source & tags** area at the
  bottom.
- Move source and folder creation under the Sources **+** menu. Create
  **New source** or **New folder** without opening Settings first.
- Add a right-click/long-press menu to custom channels with **Add sources…**
  and **Configure…**. The empty custom-channel action now opens the channel's
  source picker instead of the new-source form.
- Add an **Auto: on/off** control in the rail. Turning it off pauses scheduled
  refreshes only; manual source refresh and backfill still work.

## 0.10.0

- Add a **Database size limit (MB)** setting. If the physical DB plus WAL grows
  past it, Feed clears disposable media cache, compacts, then removes the
  oldest unsaved items in bounded batches. Saved items are never removed.
- When saved items alone approach or exceed the size limit, status and the
  maintenance panel warn to remove saved items or raise the limit. A single
  item is capped at 1 MiB of stored payload so one oversized feed cannot force
  a large delete cascade.
- Add Feed config export/import. Export a chosen set of feeds or whole
  channels (including filters, source membership, and folders) to JSON;
  import from a file or direct URL, preview feeds and channels, select all or
  individually, and add only the selected items.
- Add the Orqella `downloads` permission for saving config JSON files.

## 0.9.1

- Propagate a host-wide cooldown when any source receives a rate-limit
  response: the `Retry-After` window (60 s floor, 1 h cap) is applied to every
  source on that site, so one 429 does not turn into a burst of retries.

## 0.9.0

- Add nested source folders. Assign a source in its editor; create, rename,
  move, and delete folders in Settings. Deleting a folder re-homes its sources
  and subfolders one level up instead of deleting them.
- Collapse the Sources rail by default so channels get the space. The rail and
  folder expansion states persist per install.
- Add **Add to channel** to the source context menu. Choosing a channel adds
  the source, switches to that channel, and refreshes its items immediately.
- Space requests to the same site across sources: 750 ms for scheduled runs
  and 2 s for manual/backfill requests, instead of treating each source's full
  refresh interval as a host-wide gap. Common `www`/mobile prefixes share a
  bucket, so many channels from one service refresh politely.
- Hide the mailbox-style read/unread interface: no unread counts, Mark all
  read, Mark read, or read dimming. Read state remains an internal ranking
  signal, and the overview shows the latest items and total counts.

## 0.8.16

- Make custom channels hideable. A hidden channel leaves the rail without
  losing its filters, source membership, or position, and reappears with the
  same visibility toggle as hidden sources. Hidden channels are marked
  `hidden` when shown and stay editable in the channel manager.

## 0.8.15

- Use small preview images in lists and fetch the larger image only when the
  reader opens; the media cache still prevents repeat downloads.
- Remove blurring from opened reader media; sensitive list thumbnails can be
  blurred or shown normally with a per-install toggle.
- Suppress native image context menus so Tauri cannot open a bare image window
  and strand the app UI.

## 0.8.14

- Remove all gallery presets from the source catalog. The `json` kind is still
  available for local configuration.

## 0.8.11

- Make **Show hidden sources and their items** an actual content override:
  hidden-source rows and items appear in channels, search, counts, ranking,
  mark-all-read, and the overview while it is enabled.
- Scope the item/rank/channel/status caches by hidden-source visibility.

## 0.8.10

- Add public gallery presets for several image-board APIs. Their images are
  served directly; no credential or hotlink workaround is needed.

## 0.8.9

- Remove the image hotlink workaround for a public gallery. The source remains
  usable for metadata and original-page links; image display stays with
  sources that permit it.
- Document authenticated/credentialed JSON sources and their storage caveat.

## 0.8.8

- Add a JSON-source `media_referer` option and pass it through the media proxy
  for CDNs with hotlink protection.

## 0.8.7

- Allow JSON sources to derive `sensitive_media` from string rating values.
- Blur sensitive reader media until clicked.

## 0.8.6

- Refresh the public README and add a screenshot.
- Prevent long item titles from creating a horizontal scrollbar in the list.

## 0.8.5

- Add source-level hiding. Hidden sources leave the sidebar and all of their
  items are excluded from every channel, search, and count.
- Add **Show hidden sources** to the hidden-items section and a **Hidden
  source** toggle in the source editor.
- Add **Duplicate** to a source row; the add form opens prefilled from that
  source.

## 0.8.4

- Clarify hidden-item behavior in the manager and docs.
- Record `unhide` when an item is restored from Undo or the hidden manager, so
  the ranking signal is not left one-sided.

## 0.8.3

- Add JSON mapping templates (`title_template`, `url_template`) and a
  configurable tag separator.
- Add a **Safebooru** preset backed by the public `safebooru.org` DAPI JSON
  endpoint. The `safebooru.donmai.us` Atom endpoint is Cloudflare-blocked
  anonymously and is not usable.

## 0.8.2

- Right-click a source on desktop, long-press it on mobile, or press
  `Shift+F10`/the menu key to refresh only that source.

## 0.8.1

- Separate textual content warnings from source-known sensitive media.
- Gallery and community sensitivity now blurs the thumbnail without adding
  warning text; spoiler/CW text remains a collapsible warning.
- Reduce the blur, clip it to the thumbnail, and reveal a blurred thumbnail
  when clicked.
- Fix destructive actions in the sandboxed module iframe by replacing native
  `confirm()` with an in-page dialog.

## 0.8.0

- Proxy thumbnails and article images through the sidecar's SSRF-safe client
  and a bounded SQLite media cache; the browser no longer contacts image hosts.
- Blur thumbnails for known content warnings; mark known sensitive gallery and
  community items.
- Add a **Today** channel, **Mark all read**, a hidden-items manager, and a
  configurable auto-read delay.
- Add a declarative **Custom JSON API** source kind with field mapping, so new
  public JSON sources can be added by configuration instead of a rebuild.
- Keep browser-direct video/audio out of reader HTML; only proxied images are
  allowed.
- Keep a separate development database script for smoke tests; the live
  database is copied, never modified.
- Start from a clean learned ranking and explain the learning signals in the
  UI/docs.

## 0.7.1

- Fix stale For You/list counts after refresh, read, save, or hide
- Invalidate rank/count caches when items, sources, or reading state change
- Preserve explicit channel source scope when its last source is deleted
- All-sources toggle and empty-channel recovery in the editor
- Serialize learned-model updates, write only changed weights, and use safe
  transaction modes for state, impressions, and pruning
- Drop non-HTTP/userinfo links and guard reader/also-on URLs
- Content-warning badges and hidden snippets/thumbnails; media stays inside
  the warning disclosure
- Atomic, larger source imports; continue past invalid OPML entries
- Serialize source edits/deletes with in-flight fetches and keep backfill
  validators separate from scheduled ones
- Partial reader-mode reads for pages over 2 MB; reject private media hosts
- Keep manual/backfill pacing polite, bump ranking after impressions, and add
  hidden-item undo
- Source-name import cleanup, backup retention, and reader-mode/count/
  pagination race fixes

## 0.7.0

- Opt-in reader mode with SSRF-safe article fetch and a 2 MB cap
- JSON source import/export alongside OPML
- SQLite `VACUUM INTO` backups and a prune-now maintenance panel
- About/privacy copy covering reader mode, backups, and remote images
- Keyboard/modal focus improvements and small-screen layout polish
- Release artifact workflow, packaging script, and release checklist

## 0.6.0

- Local logistic ranking with save/hide/more/less/dwell learning
- Weight bias, clamping, 180-day lazy decay, blend ramp, and reset
- Learned-event indicator and Why-this blend report
- `feed-server eval` replay with P@10, R@50, NDCG@20, AUC, diversity, coverage

## 0.5.0

- Deterministic ranker with a 5,000-candidate cap
- Freshness, engagement, channel fit, affinity, seen/read penalties
- Diversity caps, exploration slots, and Why-this explanations
- More/less-like controls and stable ranked pagination

## 0.4.0

- Channel CRUD, source membership, filters, preview counts, and reordering
- Upstream backfill for Bluesky, Mastodon, Lemmy, PieFed, and HF daily papers
- Content warnings, source presets, needs-attention badges, Steam RSS fallback

## 0.3.0

- Bluesky, Mastodon, Lemmy, PieFed, arXiv, Hugging Face, Steam, YouTube, GitHub
- Cursor persistence and arXiv/HF cross-source dedupe

## 0.2.5

- Markdown/HTML reader rendering, thumbnails, resizable reader, source scrolling

## 0.2.0

- M1 reader: link feeds, RSS/Atom/JSON Feed, gallery support, OPML, FTS
