# Declarative Connector Pipelines — Implementation Plan

Status: Phase 10 and Phase 11 complete; release pending request

Branch: `pipeline-connector`

Base: `b74849f` (`Make source examples compact and connector-first`)

Target: next unpublished Feed release (breaking; version decided at release time)

## 1. Goal

Replace the remaining site-specific connector modules with one general
**pipeline** connector. A pipeline is a declarative sequence of fixed steps:
fetch, resolve, expand, filter, map, fall back. It is not a scripting language.
It has no loops, expressions, arbitrary headers, or arbitrary code.

The end state:

- One engine understands HTTP, JSON, HTML extraction, pagination, hydration,
  filtering, mapping, fallback, and provider auth.
- Every source is a pipeline. There is one engine kind, `pipeline`; there are
  no per-site source kinds, recipe adapters, or compatibility wrappers.
- The old per-site kinds and config shapes disappear. Their useful metadata
  moves into a `template` profile used only for editing, presentation, and
  ranking.
- A one-time local DB migration converts the existing sources to pipeline
  definitions while preserving source IDs, items, reading state, channels,
  folders, credentials, and retention settings.
- Built-in examples are pipeline templates, not source types. The add/edit
  dialog exposes the pipeline directly, with JSON validation and a trace view.

## 2. Non-goals

- Backward compatibility with old source kinds, config shapes, cursor shapes,
  config exports, or MCP clients. Only the local database is migrated.
- Arbitrary JavaScript, Lua, or expression evaluation in source configs.
- User-supplied executable code, WASM plugins, or dynamic linking.
- Custom HTTP methods beyond `GET` and `POST`.
- Arbitrary secrets or secret-bearing headers in pipeline JSON.
- Bypassing the existing SSRF-safe HTTP client, redirect policy, response caps,
  sanitizer, or normalization pipeline.
- Releasing or tagging as part of the implementation branch.

## 3. Why the current boundary exists

The existing `http` connector does exactly one request and one mapping:

- one `GET`
- one JSON payload
- dotted/JSON-pointer field mapping
- optional `next_url` pagination
- optional backfill URL

That cannot express:

| Existing connector | Required behavior |
| --- | --- |
| Hacker News | list endpoint returns IDs; each item needs a second request |
| Hugging Face daily papers | backfill pages backward by calendar date |
| AniList | POST GraphQL + page/high-water cursors + backfill |
| Steam | language detection/filter + RSS fallback |
| Civitai | per-model and per-media sensitive filtering |
| YouTube | channel handle/URL resolution + optional API credential + RSS fallback |
| Twitch | provider token + login-to-user-ID resolution + multiple endpoints |
| Bluesky/Mastodon/Lemmy/PieFed | protocol-shaped payloads and cursor/link-header paging |
| Wander | randomized sampling across several unrelated providers |

The pipeline should absorb the first six, using auth and resolve primitives
where needed. Protocol quirks become reusable transforms. Wander may remain a
sampler step rather than a normal request pipeline.

## 4. Architecture

```text
source row
  kind = "pipeline" + template + content_mode + config(pipeline)
      |
      v
pipeline template metadata
  editing fields, colors, family, defaults
      |
      v
pipeline adapter
  validate schema -> resolve variables -> run steps -> paginate -> map -> FetchResult
      |
      +--> safe HTTP client
      +--> auth manager (provider token/key)
      +--> fixed transforms (language, media, dates, HTML)
      +--> normalize::prepare (template-aware)
```

### 4.1 Source model (clean break)

Sources become pipeline documents:

```json
{
  "pipeline": { "version": 1, "steps": [] },
  "params": {},
  "credential_id": null
}
```

- `sources.kind` remains only as the engine identifier and is `pipeline` for
  every row.
- `sources.template` is a new nullable profile id such as `hackernews`,
  `rss`, `json`, `anilist`, `youtube`, `twitch`, `wander`, or `custom`. It is
  metadata for editing, colors, ranking, and migration; it never selects a
  different engine.
- `sources.content_mode` is a new `article` or `media` value. It replaces the
  current SQL checks for `youtube` and `twitch` and works for custom video
  pipelines too.
- `config_json` stores the pipeline document. `params` are optional retained
  values used to regenerate a built-in template; the pipeline is authoritative.
- Source name, labels, folder, interval, retention, enabled, hidden, and
  created timestamps remain columns and are preserved by migration.
- `cursor_json` and `backfill_cursor_json` hold pipeline cursor state. They are
  reset during migration because the old cursor shapes are not retained.
- `etag` and `last_modified` are reset during migration.
- There are no recipe adapters and no per-site connector registry. The ingest
  layer always resolves the one pipeline adapter.

### 4.2 Source metadata after the kinds collapse

Collapsing every source to `pipeline` removes the implicit source-kind signals
used elsewhere. Replace them explicitly:

- `normalize::prepare` takes the source template, not the engine kind, so item
  tags can still be `hackernews`, `rss`, etc.
- Ranking's source-kind feature and freshness half-life use the template.
- Source dots and colors use the template.
- Reader/content checks use `content_mode`, not a hard-coded kind list.
- `SourceView` exposes `engine`, `template`, and `content_mode`; item views
  expose the source template instead of a misleading `source_kind` of
  `pipeline`.
- Custom pipelines default to `template = "custom"` and `content_mode =
  "article"`. A pipeline may declare `output.content_mode = "media"` when its
  items are video or gallery entries.

### 4.3 Proposed modules

```text
backend/src/pipeline/
  mod.rs          schema types, PipelineAdapter, validation entry points
  schema.rs       serde types and version checks
  path.rs         dotted paths and JSON Pointer resolution
  template.rs     variable substitution and escaping
  steps.rs        http / expand / resolve / transform / filter / map / fallback / sample
  pagination.rs   none / next_url / cursor / page / date / link_header / high_water
  mapping.rs      shared field mapping extracted from json_api.rs
  filters.rs      fixed condition operators
  transforms.rs   fixed named transforms
  trace.rs        redacted step trace for test/debug
  limits.rs       step/request/fan-out/response/item budgets
```

`backend/src/adapters/pipeline.rs` remains a thin `Adapter` implementation so
the registry and ingest layer do not depend on pipeline internals.

### 4.4 Shared primitives to extract

- Mapping code currently inside `adapters/json_api.rs`.
- URL host validation and relative URL resolution.
- Date parsing/formatting helpers.
- Language detection wrapper around `whatlang`.
- Media filtering helpers.
- Request rate limiting currently owned by `IngestService`; move the limiter
  into a shared module and pass it through `FetchContext` so a pipeline can
  space requests across multiple hosts.

### 4.5 Interfaces that must change

- `Adapter::supports_backfill` becomes
  config-aware because both depend on the pipeline definition.
- `FetchContext` gains the shared request limiter.
- `HttpResponse` exposes an allowlisted `Link` value for pagination.
- `SafeClient` can POST JSON with caller-provided allowlisted headers.
- `sources` gains `template` and `content_mode`; `SourceRow` and `SourceView`
  carry them. `SourceView` also exposes computed `supports_backfill`.
- `normalize::prepare`, rank freshness/affinity, source dots, and reader/media
  checks use `template` or `content_mode` instead of the old per-site kind.
- The UI no longer has a source-kind picker. It shows pipeline template chips
  and the pipeline editor.
- `catalog.rs` is replaced by `pipeline_templates`: template id, label, family,
  fields, content mode, defaults, and a function or JSON document that builds
  the pipeline.
- `config_transfer` moves to a pipeline-config format; old exports are not
  imported.
- MCP source tools accept pipeline templates and pipeline configs.

## 5. Pipeline schema v1

Top-level document:

```json
{
  "version": 1,
  "steps": [],
  "pagination": { "type": "none" },
  "backfill": { "type": "none" },
  "limits": {
    "max_steps": 12,
    "max_requests": 80,
    "max_items": 200,
    "max_fanout": 40,
    "max_response_bytes": 10485760,
    "max_total_bytes": 33554432,
    "max_duration_ms": 90000
  }
}
```

### 5.1 Variables

Templates use `{name}` and `{path.to.value}`. Substitution is typed where the
target is JSON: a string that is exactly one placeholder becomes the typed
value (number, boolean, object, or array); a mixed string becomes a string.
String substitution URL-encodes values when the variable is in a URL query, and
leaves them raw in a JSON body unless an explicit `encode` transform is used.

Variable sources:

- `config.params.*` — optional retained template parameters.
- `config.credential_id` — saved connection id, never a secret value.
- `cursor.*` — scheduled cursor state.
- `backfill.*` — backfill cursor state.
- `steps.<id>.*` — output of an earlier step.
- `item` — current item inside an `expand` request.
- `page` / `limit` — pagination values.
- `now` / `today` — current time values, fixed once per fetch.

Rules:

- Step ids are unique, lowercase, `[a-z0-9_-]+`, and forward references are
  rejected.
- A missing variable fails validation for static config and fails the step at
  runtime for data-dependent values, unless `default` is provided.
- No nested template expansion. A substituted value is never re-scanned.
- Braces in literal text are escaped as `{{` and `}}`.

### 5.2 Step types

#### `http`

```json
{
  "type": "http",
  "id": "page",
  "method": "POST",
  "url": "https://graphql.anilist.co",
  "query": {},
  "body": { "query": "...", "variables": { "page": "{page}" } },
  "auth": { "credential": "connection-id" },
  "parse": "json",
  "max_bytes": 1048576
}
```

- `method`: `GET` or `POST`.
- `parse`: `json`, `text`, or `html`. Default `json`.
- `auth.inject`: `bearer`, `header`, or `query`, with an explicit name.
- No arbitrary headers in v1. `Accept` and content type are derived from
  `parse`/`body`.
- Conditional `If-None-Match` / `If-Modified-Since` only on the first scheduled
  request.
- The step result keeps a small allowlist of response headers needed by
  pagination, currently `Link`, `ETag`, and `Last-Modified`. Raw headers are not
  exposed to mapping or trace output.

#### `feed`

```json
{
  "type": "feed",
  "id": "items",
  "url": "https://store.steampowered.com/feeds/news/app/{app_id}/?cc=US&l=english"
}
```

- Reuses the existing RSS/Atom/JSON Feed parser and item normalization.
- Used directly for feed sources and inside fallback branches where an API has
  an RSS fallback.
- Supports the same conditional request and response-cap rules as `http`.

#### `expand`

```json
{
  "type": "expand",
  "id": "items",
  "from": "ids",
  "url": "https://hacker-news.firebaseio.com/item/{item}.json",
  "concurrency": 4,
  "max_items": 40,
  "skip_nulls": true
}
```

- `from` must resolve to an array.
- Each array element is bound to `{item}`.
- Results are an array in input order.
- A failed item becomes a warning; the fetch fails only if every item fails.
- Nested expansion is rejected in v1.

#### `resolve`

```json
{
  "type": "resolve",
  "id": "channel_id",
  "from": "config.channel",
  "fetch": "https://www.youtube.com/{value}",
  "extract": {
    "type": "regex",
    "pattern": "\"channelId\":\"(UC[A-Za-z0-9_-]+)\"",
    "group": 1
  }
}
```

- Resolves a config value or step value into a scalar/object used by later
  steps.
- Resolve requests are `GET` only in v1.
- Extraction types: `json` path, `regex`, or `url` part.
- Exactly one match is required. Multiple matches fail unless `first: true`.
- Resolved values can be cached in the cursor when they are stable.

#### `filter`

```json
{
  "type": "filter",
  "from": "items",
  "where": [
    { "path": "type", "in": ["story", "job", "poll"] },
    { "path": "deleted", "equals": false }
  ],
  "mode": "all"
}
```

- `mode`: `all` or `any`, default `all`.
- Operators: `exists`, `equals`, `not_equals`, `in`, `not_in`, `contains`,
  `starts_with`, `ends_with`, `regex`, `gt`, `gte`, `lt`, `lte`, `length_gt`,
  `length_lt`.
- Type mismatch is a failed condition, not a panic.
- Regexes are length-limited and compiled once per fetch.
- `filter` operates on JSON step outputs before `map`. Filtering on mapped item
  fields uses mapping/media rules instead of a second filter dialect.

#### `map`

```json
{
  "type": "map",
  "id": "items",
  "from": "items",
  "mapping": {
    "id": "id",
    "title": "title",
    "url": "url",
    "published": "time",
    "author": "by",
    "score": "score",
    "comments": "descendants"
  }
}
```

- The final step must produce normalized items: `map`, `feed`, `sample`, or a
  `fallback` whose branches do.
- Reuses and extends the existing mapping contract.
- Outputs `NormalizedItem`s.

#### `fallback`

```json
{
  "type": "fallback",
  "id": "items",
  "branches": [
    { "steps": [ ... ] },
    { "steps": [ ... ] }
  ],
  "on": ["http_error", "empty"]
}
```

- Branches are complete sub-pipelines.
- `on` controls whether HTTP errors, parse errors, empty results, or any of
  them trigger the next branch.
- Auth errors should not be silently swallowed by a fallback unless explicitly
  listed.

#### `sample`

Optional, phase 8. Runs several sub-pipelines and returns a random sample.

```json
{
  "type": "sample",
  "samples": 2,
  "from": ["blogs", "curiosities", "tech"]
}
```

Wander is the main user. If this becomes too specific, keep it as a sampler
step inside the pipeline rather than reintroducing a second source engine.

## 6. Pagination and backfill

Pagination and backfill share a shape:

```json
{
  "type": "cursor",
  "from": "page",
  "cursor": "data.cursor",
  "param": "cursor",
  "has_more": "data.has_next"
}
```

Modes:

| Type | Fields | Used by |
| --- | --- | --- |
| `none` | — | single-page APIs |
| `next_url` | `from`, `path`, `max_pages` | generic JSON APIs |
| `cursor` | `from`, `cursor`, `param`, `has_more` | Bluesky, Mastodon, HF |
| `page` | `param`, `start`, `max_pages`, `has_more` | AniList |
| `date` | `param`, `cursor_key`, `step` or `step_days`, `min_date` | HF daily papers |
| `link_header` | `rel`, `max_pages` | Mastodon |
| `high_water` | `field`, `cursor_key`, `direction`, `compare` | AniList, feeds without cursors |

`high_water` filters raw items against the stored cursor before mapping. The
next cursor is the highest/lowest observed value according to the declared
direction, including values that were filtered out, so an out-of-order page
cannot move the watermark backward.

Backfill rules:

- Scheduled fetches always fetch the newest page and update `cursor_json`.
- Backfill reads `backfill_cursor_json`, never schedules, and never changes the
  scheduled cursor.
- If no backfill cursor exists, pipelines that support it may use
  `oldest_external_id` as a starting point.
- A backfill stops on an empty page, `has_more: false`, a repeated cursor, a
  configured max page count, or the minimum date.
- A scheduled fetch with a 304 must not advance the backfill cursor.
- ETag/Last-Modified apply only to the first scheduled request.

Cursor shape:

```json
{ "v": 1, "data": { "cursor": "abc" } }
```

Validation rejects oversized cursors (for example over 8 KB). Migration resets
the old cursor and backfill state; the new runtime accepts only the versioned
pipeline cursor shape.

## 7. Mapping contract

The pipeline mapping includes the old JSON mapping fields and adds:

- `dedupe_url` — canonical URL for cross-source grouping.
- `static_tags` — tags added to every mapped item.
- `raw` — path or `false`; caps the stored raw payload.
- `media_filter` — optional fixed filter applied after media extraction.
- `content_warning` / `sensitive_media` remain supported as now.

Type rules:

- A missing required `id` falls back to the item URL; items with neither are
  skipped.
- A missing `title` becomes `(untitled)`.
- Numbers, booleans, and dates are coerced only by named rules, never by
  implicit string parsing.
- Relative URLs resolve against the request URL that produced the item.
- Templates never recursively expand.
- Media may be an array of strings or objects, as today.
- The pipeline may not bypass `normalize::prepare` or `ammonia` sanitization.

## 8. Auth and credentials

Pipeline auth references a saved connection id, never a secret:

```json
"auth": {
  "credential": "connection-id",
  "inject": "query",
  "name": "api_key"
}
```

- Empty `credential` uses the source-level `config.credential_id`.
- Empty `inject` or `name` uses the connection's saved defaults.
- Connection kinds are `token`, `api_key`, `basic`, `twitch`, and `youtube`.
- `twitch` refreshes and caches an app token and adds `Client-Id`.
- `youtube` returns the stored API key.
- A missing or deleted connection is a validation error, not a 401 loop.
- Trace output contains step output only; it never includes request headers,
  authorization values, connection secrets, or credential ids.
- A pipeline cannot read the secret JSON directly.
- Different auth steps may use different connections.

Twitch and YouTube become pipelines with `resolve` steps:

- Twitch: login -> user ID -> streams/videos/users.
- YouTube: handle/URL -> `UC...` ID -> RSS or Data API.

## 9. Runtime integration

- `PipelineAdapter::validate` parses and validates the schema, resolves static
  config values, validates every URL with the same SSRF rules, and returns the
  primary host for the ingest limiter.
- Auth steps reference connection ids and may mix connections. Validation
  checks that every literal connection exists; runtime injection uses the
  connection's kind and saved injection.
- `Adapter::supports_backfill` accepts the source config; there is no recipe
  layer left to declare it separately. Update `validate_source_credential`
  and the ingest backfill gate accordingly.
- `SourceView` should expose a computed `supports_backfill` so the UI can show
  "Older" only for pipeline sources that actually declare backfill.
- `PipelineAdapter::fetch` runs the steps, applies pagination, maps items, and
  returns the existing `FetchResult`.
- `FetchContext` gains a shared rate limiter so each HTTP step waits per host.
- The safe HTTP client needs POST calls with caller-provided allowlisted
  headers and an `HttpResponse.link` field. Trace and mapping must never see
  the full raw header map.
- `ctx.max_items` caps final mapped items; fan-out has its own cap.
- A total request/deadline budget prevents one pipeline from monopolizing the
  scheduler.
- Partial `expand` failures become warnings; a source with zero successful
  items and at least one error returns an error.
- `not_modified` is set only when the first scheduled request is a 304.
- Cancellation drops the fetch future and aborts in-flight requests.

Error mapping:

- 401/403 -> `Auth`
- 404/410 -> `Permanent`
- 429 -> `RateLimited` with `Retry-After`
- 5xx/network/DNS -> `Transient`
- invalid schema/template -> `InvalidConfig`
- bad JSON/HTML/regex -> `Parse` or `InvalidConfig` depending on whether it is
  deterministic for the config

## 10. Catalog, UI, and API

### 10.1 Catalog

The per-site `source_kinds` catalog is removed. Replace it with
`pipeline_templates`:

- `id`, `label`, `description`, `family`
- icon/color hint for source dots
- `content_mode`: `article` or `media`
- default and minimum refresh interval
- computed `supports_backfill`
- optional user fields used to edit template parameters
- a builder or bundled JSON document that expands those parameters into a
  pipeline

Templates are examples and metadata. They are not source types and never select
a different engine.

- `/api/v1/meta` returns `pipeline_templates`, `pipeline_schema_version`, and
  built-in channel/filter metadata. It no longer returns `source_kinds` or
  `source_presets`.
- Limit the total template payload so `/api/v1/meta` stays small.
- Include templates for HN, HF daily papers, AniList, Steam, Civitai, Bluesky,
  Mastodon, Lemmy, PieFed, YouTube, Twitch, Wander, RSS, and generic JSON.
- `SourceView` exposes `engine`, `template`, `content_mode`, and computed
  `supports_backfill`.

### 10.2 Source dialog

- Keep compact template chips; no connector selector and no source-kind list.
- Clicking a template fills its optional parameter fields and the generated
  pipeline JSON.
- For a known template, show its fields above a collapsed **Pipeline JSON**
  editor. Editing the JSON directly marks the source as `custom` unless it
  still matches the generated output.
- For a custom pipeline, show the JSON editor directly.
- Show **Validate** and **Trace** actions. Trace shows each step: id, status,
  request host/method, response status, item count, cursor before/after,
  warnings, and the first 3 mapped items.
- Never render tokens, raw auth headers, or credential secrets in the trace.

### 10.3 API

- `GET /api/v1/meta` returns `pipeline_templates`, not `source_kinds`.
- `POST /api/v1/sources/pipeline/validate`
  - body: `{ "pipeline": {...}, "params": {...}, "credential_id": "..." }`
  - no network
  - returns normalized pipeline summary, derived template, content mode, and
    errors
- `POST /api/v1/sources/pipeline/trace`
  - body: same, optional `cursor`, `backfill`, `max_items`
  - runs one fetch with a short budget
  - returns redacted trace and up to N mapped items
- `POST /api/v1/sources` and `PATCH /api/v1/sources/{id}` accept the pipeline
  document instead of a per-kind config.
- `SourceView` and item views expose `template`/`content_mode` where they
  previously exposed a misleading source kind.
- MCP catalog and source creation tools use pipeline templates.
- `config_transfer` moves to a new pipeline-config format. Old exported
  configs are rejected with a clear message instead of being half-imported.
- OPML import creates pipeline sources with the `rss` feed template; OPML
  export selects feed pipelines.

Secrets never leave the auth manager. Trace responses must be structurally
redacted, not filtered by string matching.

## 11. Clean-break migration plan

This is not a compatibility release. The old source kinds are removed. The only
migration target is the local `feed.db` and its module data.

### 11.1 One-time local DB migration

The migration must be a real, testable step, not a runtime compatibility layer.

Inputs and outputs:

- Stop the module and back up the database and module data directory.
- Run the migration on a copy first, then on the live database.
- Preserve source IDs, names, labels, folders, intervals, retention,
  enabled/hidden state, and creation timestamps.
- Preserve `items` and `item_state` (read, saved, hidden, dwell, seen),
  channels, channel sources, folders, connections/tokens, interactions,
  impressions, rank history, media cache, FTS data, and semantic data.
- Add `sources.template` and `sources.content_mode`; set `sources.kind =
  'pipeline'`. `content_mode` is `media` for the old YouTube and Twitch
  sources and `article` for the rest; custom pipelines may override it.
- Replace `config_json` with `{ "pipeline": {...}, "params": {...}?,
  "credential_id": ...? }`.
- Reset `cursor_json`, `backfill_cursor_json`, `etag`, and `last_modified`.
- Preserve `last_fetch_at`/`last_success_at` as history, clear the previous
  error/backoff, and set `next_fetch_at` near now so the new build re-fetches.
- Validate every resulting pipeline before committing. Any invalid row aborts
  the whole migration and leaves the old database untouched.
- Rollback is restoring the backup; no down-migration is attempted.

Old-kind mapping:

| Old kind | New template | Migration notes |
| --- | --- | --- |
| `rss` | `rss` | `feed` step with the old URL |
| `json` | `json` | `http` + `map`, preserving mapping |
| `lobsters` | `lobsters` | feed/tag parameters become pipeline values |
| `github` | `github` | feed step + static tags; branch/feed preserved |
| `arxiv` | `arxiv` | feed step + static tags + dedupe URL transform |
| `hackernews` | `hackernews` | list+expand+filter+map; query uses Algolia |
| `huggingface` | `huggingface` | modes become templates; daily papers uses date cursor |
| `steam` | `steam` | HTTP step + language filter + feed fallback |
| `civitai` | `civitai` | HTTP step + media filters |
| `anilist` | `anilist` | POST GraphQL + page/high-water cursor |
| `youtube` | `youtube` | resolve + auth/API or feed fallback |
| `twitch` | `twitch` | auth + resolve + endpoint steps |
| `bluesky` | `bluesky` | XRPC + cursor pagination |
| `mastodon` | `mastodon` | endpoint + link/cursor pagination |
| `lemmy` | `lemmy` | community resolution + post listing |
| `piefed` | `piefed` | community/topic/feed resolution + listing |
| `wander` | `wander` | sampler step |
| anything else | — | fail the migration; do not guess |

The migration tool:

- A one-time script or temporary `migrate` binary, not runtime code.
- Reads old `kind`/`config_json`, chooses a pipeline template, and writes the
  expanded pipeline and metadata.
- Supports `--dry-run`, `--db <path>`, and `--backup <path>`.
- Run as `feed-server migrate --db <path> [--backup <path>] [--dry-run]`.
- Makes no network requests.
- Uses the same pipeline template builders as the UI so migration and new
  sources cannot drift.
- Reports per-kind counts and the list of rows that would change.

### 11.2 Phases

### Phase 0 — plan and branch

- [x] Create `pipeline-connector`.
- [x] Write this plan.
- [ ] Commit the plan revision on the branch.

### Phase 1 — schema and primitives (complete)

- [x] Add `pipeline` module skeleton and schema types.
- [x] Implement dotted path and JSON Pointer resolution.
- [x] Implement template parsing/substitution and escaping.
- [x] Implement fixed filter operators.
- [x] Implement fixed transform registry.
- [x] Extract shared mapping from `json_api.rs`.
- [x] Extract the per-host request limiter into a shared module
  (`HostLimiter` already lived in `http_client.rs`).
- [x] Extend the safe client for allowlisted POST headers and `Link` capture.
- [x] Add request/deadline budget helpers.
- [x] Add `sources.template` and `sources.content_mode` schema migration.
- [x] Add `pipeline_templates` metadata and builder interface.
- [x] Unit tests for all primitives.

### Phase 2 — single-request pipeline (complete)

- [x] `http` step with GET/POST, JSON/text/HTML parsing.
- [x] `feed` step that reuses the RSS/Atom/JSON Feed parser.
- [x] `map` step and final-item collection.
- [x] `pagination: none` and `next_url` backfill cursors.
- [x] `PipelineAdapter` registered for the `pipeline` kind. Legacy adapters
  remain until the migration phases remove them.
- [x] Config-dependent `supports_backfill` trait
  methods and computed `SourceView` capability.
- [x] Template-driven source metadata (`template`, `content_mode`, and
  `pipeline_templates` family metadata).
- [x] Validation endpoint and trace endpoint.
- [x] Unit/schema tests plus live JSON and RSS smoke tests.

### Phase 3 — cursors and backfill

- [x] `cursor`, `page`, `date`, `link_header`, and `high_water` pagination.
- [x] Versioned pipeline cursor shape (`{ "v": 1, "data": {...} }`).
- [x] Backfill isolation and stop conditions.
- [x] Pipeline templates for Hugging Face and AniList.
- [x] Migration mappings for both.
- [x] Behavior comparison tests against the old implementations while they
  still exist.
- [x] Live smoke tests for Hugging Face daily papers and AniList.

### Phase 4 — hydration

- [x] `expand` step with concurrency, item cap, partial failures, and warnings.
- [x] Pipeline templates for Hacker News list/search modes.
- [x] Migration mapping and behavior comparison tests.

### Phase 5 — filters, transforms, fallback

- [x] Language detection and filtering transform.
- [x] Media filtering transform.
- [x] Fixed transforms needed by Steam and Civitai.
- [x] `fallback` step with explicit trigger reasons.
- [x] Pipeline templates for Steam and Civitai.
- [x] Migration mappings and behavior comparison tests.

### Phase 6 — auth and resolution

- [x] Wire the shared rate limiter through `FetchContext`.
- [x] Auth injection and redaction.
- [x] `resolve` step for JSON, regex, and URL parts.
- [x] Pipeline templates for YouTube and Twitch.
- [x] Migration mappings and behavior comparison tests.

### Phase 7 — social protocols

- [x] AT Protocol mapping transform for Bluesky.
- [x] ActivityPub/Mastodon/Lemmy/PieFed mapping transforms.
- [x] Link-header and cursor pagination for social feeds.
- [x] Community/feed ID resolution where needed.
- [x] Pipeline templates for Bluesky, Mastodon, Lemmy, and PieFed.
- [x] Migration mappings and behavior comparison tests.

### Phase 8 — sampler

- [x] Decide whether Wander becomes a `sample` step or a sampler sub-engine
  inside the pipeline.
- [x] Preserve deck selection, samples per deck, language, and dedupe behavior.
- [x] Make sampling deterministic in tests and avoid duplicate items across
  decks.
- [x] Pipeline template and migration mapping for Wander.

### Phase 9 — migration tool and local DB conversion

- [x] Implement the one-time migration tool.
- [x] Dry-run on a copy of the live database.
- [x] Verify all source counts, item counts, item state, channels, folders,
  credentials, and interactions are preserved.
- [x] Validate every generated pipeline.
- [x] Fetch one source per template and refresh the ported sources on the copy.
- [x] Back up the live database, run the migration, and start the new build.
- [x] Audit all 231 sources in the UI and API.

### Phase 10 — cleanup and release

- [x] Delete `recipes.rs`, `RecipeAdapter`, the per-site adapters, and the old
  `source_kinds` catalog.
- [x] Keep only the pipeline adapter, RSS feed parser helper, auth manager, and
  HTTP client.
- [x] Update `docs/CUSTOM_SOURCES.md`, `docs/DESIGN.md`, README, and CHANGELOG
  for the pipeline model and breaking migration.
- [x] Run `scripts/check.sh`.
- [x] Do not release, tag, or update the module index until requested.

### Phase 11 — guided pipeline editor

Status: implemented; see [`PIPELINE_EDITOR_PLAN.md`](PIPELINE_EDITOR_PLAN.md).

- [x] Add a complete schema-driven editor contract for every step, mapping,
  condition, pagination, auth, transform, limit, and output field.
- [x] Replace the source modal and connector selector with a full-height
  pipeline editor.
- [x] Build guided editors for nested steps, mappings, JSON trees, filters,
  fallbacks, and pagination.
- [x] Add inline validation, trace-powered path insertion, examples, drafts,
  and import/export.
- [x] Remove `source_kinds` compatibility metadata and the template-generated
  source form once the new editor is live.

## 12. Testing strategy

### Unit

- Path resolution: dot paths, JSON Pointer, arrays, missing values, escaped
  dots, root arrays, type mismatches.
- Feed step: invalid XML, HTML error pages, empty feeds, relative links,
  encoding, date formats, duplicate entries.
- Templates: all variable kinds, missing values, defaults, escaping, URL
  encoding, braces, Unicode.
- Filters: every operator, missing/null/false/0, arrays, regex limits.
- Pagination: every mode, relative/absolute URLs, link headers, repeated
  cursors, date steps, high-water comparisons.
- Mapping: every field, templates, media, tags, dates, URLs, dedupe.
- Schema: unknown versions, duplicated ids, forward references, cycles,
  unsupported steps, limit overflow.

### Fixture and behavior comparison

For every migrated connector, while its old implementation still exists:

1. Keep the old connector's fixtures.
2. Run the old adapter and the pipeline against the same fixture.
3. Compare `NormalizedItem` fields, item order, tags, media, cursor, and
   warnings.
4. Run scheduled, backfill, empty-page, and error fixtures.

This is a development check, not a runtime compatibility promise. Delete the
old implementation once the pipeline and migration mapping are verified.

### Migration

- Dry-run on a copy of the live database.
- Every old kind maps to a template; unknown kinds fail closed.
- Source IDs, item counts, reading state, channels, folders, credentials,
  interactions, and retention are preserved.
- Every generated pipeline validates.
- Cursors and HTTP cache state are reset; next fetch is scheduled soon.
- A failed validation leaves the old database untouched.
- One source per template fetches successfully after migration.

### Integration and semantics

- Mock HTTP server or injectable client for multi-step requests.
- 304, 401/403, 404, 429, 5xx, timeout, oversized response, redirect.
- Partial `expand` failures.
- Fallback trigger and non-trigger cases.
- Credential present/absent/expired.
- Concurrent refresh and backfill with the source lock.
- Template-driven item tags, rank half-life, and source dot color.
- `content_mode` controls reader content and thumbnail/media treatment.
- Custom pipelines default to `custom`/`article` and can opt into `media`.

### Security

- SSRF: loopback, private, link-local, multicast, cloud metadata, redirects.
- Header injection and CRLF in templates.
- Template injection: substituted values never re-expand.
- Secret leakage in trace, logs, errors, and raw JSON.
- Oversized responses, decompression bombs, huge arrays, regex denial of
  service, fan-out exhaustion.
- GraphQL/JSON body is encoded as data; variables cannot inject query text.

### UI and live smoke

- Compact template chips, no inner scroll.
- Pipeline JSON validation and trace.
- Template fields and **Pipeline JSON** stay in sync.
- Existing source edit preserves template, content mode, name, labels, folder,
  and retention.
- Live test one source per template and refresh all migrated sources.
- 231-source round-trip on a copy of the live database.

## 13. Edge-case checklist

### Schema and validation

- [ ] Unknown `version`.
- [ ] Missing/empty `steps`.
- [ ] Duplicate step ids.
- [ ] Forward references.
- [ ] Cyclic step references.
- [ ] Unsupported step type, method, operator, transform, or pagination.
- [ ] Unknown top-level keys: reject or warn explicitly.
- [ ] Oversized config.
- [ ] Too many steps, requests, items, or fan-out.
- [ ] Invalid limits (zero, negative, over maximum).
- [ ] Pipeline config provided as a JSON string instead of object.
- [ ] Unknown template id.
- [ ] Template params that do not produce a valid pipeline.
- [ ] A pipeline whose generated output no longer matches its stored template
  metadata.
- [ ] Old kind not present in the migration mapping table.

### Templates and paths

- [ ] Missing variable.
- [ ] Null vs empty string.
- [ ] Boolean/number substitution into JSON vs text.
- [ ] Arrays/objects substituted into a URL.
- [ ] Braces in literal text and double-brace escaping.
- [ ] Repeated placeholders.
- [ ] Unicode and percent-encoding.
- [ ] Reserved variable names.
- [ ] JSON Pointer escaping (`~0`, `~1`).
- [ ] Array index out of range.
- [ ] Missing path in one item but not another.
- [ ] Root array, root scalar, and duplicate keys.

### HTTP

- [ ] 200 with non-JSON body and `parse: json`.
- [ ] 204/205.
- [ ] 304 on first page and on later pages.
- [ ] 401/403 vs 404/410 vs 429 vs 5xx classification.
- [ ] `Retry-After`.
- [ ] Relative `Location` and relative next URLs.
- [ ] Redirects to a blocked host.
- [ ] DNS/SSRF rejection.
- [ ] Response truncation and max bytes.
- [ ] gzip/brotli/deflate.
- [ ] Timeout and cancellation.
- [ ] POST body content type and size.
- [ ] GraphQL errors returned with HTTP 200.
- [ ] HTML parse for channel resolution.
- [ ] Feed step: invalid XML, HTML error page, empty feed, relative links,
  encoding, date formats, duplicate entries, malformed JSON Feed, 304.
- [ ] Custom header attempts rejected.
- [ ] Authorization value absent, expired, or wrong provider.

### Pagination and backfill

- [ ] Missing cursor.
- [ ] Null or empty cursor.
- [ ] Repeated cursor.
- [ ] Cursor cycle.
- [ ] `has_more` missing.
- [ ] `has_more: false` but items present.
- [ ] `has_more: true` but empty page.
- [ ] Page overflow and max pages.
- [ ] Date underflow and minimum date.
- [ ] Same-day daily-paper pages.
- [ ] High-water equal to cursor.
- [ ] Out-of-order high-water values.
- [ ] Filtered high-water items and cursor advancement.
- [ ] Numeric vs string comparison.
- [ ] Link header with multiple links.
- [ ] Missing or malformed Link header.
- [ ] Relative link URL.
- [ ] Off-host next URL.
- [ ] Backfill with no cursor and no oldest item.
- [ ] Backfill must not overwrite scheduled cursor.
- [ ] 304 must not advance backfill.
- [ ] Migration clears any old cursor state.
- [ ] Corrupt cursor JSON.
- [ ] Cursor over the size limit.

### Expand and resolve

- [ ] Empty list.
- [ ] Non-array list.
- [ ] Primitive list entries.
- [ ] Duplicate IDs.
- [ ] 404/deleted items.
- [ ] Partial item failures.
- [ ] Every item fails.
- [ ] Ordering.
- [ ] Concurrency cap.
- [ ] Fan-out cap.
- [ ] Nested expand rejected.
- [ ] Resolve JSON path missing.
- [ ] Resolve regex no match.
- [ ] Resolve regex multiple matches.
- [ ] Resolve URL with missing host/path.
- [ ] Resolved ID cached in cursor.
- [ ] Resolve requires auth.

### Filters and transforms

- [ ] Missing field.
- [ ] Null vs false vs zero.
- [ ] Array field: any vs all semantics.
- [ ] Case sensitivity.
- [ ] Invalid regex.
- [ ] Expensive regex.
- [ ] Language detection low confidence.
- [ ] Language filter with mixed-language items.
- [ ] Empty media array.
- [ ] Media entries missing dimensions/alt/URL.
- [ ] Sensitive-media filters.
- [ ] Content warning mapping.
- [ ] Date parsing with timezone.
- [ ] HTML to text and Markdown.

### Mapping

- [ ] Missing external id and URL.
- [ ] Missing title.
- [ ] URL template fallback.
- [ ] Relative URLs.
- [ ] Invalid URL.
- [ ] Author URL template.
- [ ] Tags as array vs separated string.
- [ ] Media as array of strings vs objects.
- [ ] Media dimensions as strings vs numbers.
- [ ] Summary vs content.
- [ ] `content_format`.
- [ ] Score/comments as strings vs numbers.
- [ ] Raw payload size cap.
- [ ] Duplicate external ids in one page.
- [ ] Dedupe URL normalization.

### Source metadata and templates

- [ ] `template` is null for custom pipelines and known for built-ins.
- [ ] `content_mode` is `article` for ordinary feeds and `media` for video or
  gallery pipelines.
- [ ] Unknown template metadata falls back to custom display without changing
  the pipeline.
- [ ] Template fields regenerate the pipeline; direct JSON edits mark it
  custom.
- [ ] Source dot color and family use the template, not the engine kind.

### Migration

- [ ] Database backup exists before migration.
- [ ] Every old kind is in the mapping table.
- [ ] Source IDs, names, labels, folders, intervals, retention, and enabled/
  hidden state are preserved.
- [ ] Item counts, item state, saved/hidden flags, dwell, and seen counts are
  preserved.
- [ ] Channels, channel sources, folders, credentials, interactions, impressions,
  rank history, media cache, FTS, and semantic data are preserved.
- [ ] Configs become valid pipeline documents.
- [ ] Cursors, backfill cursors, ETag, and Last-Modified are cleared.
- [ ] Last error/backoff is cleared and the next fetch is near now.
- [ ] A single invalid row aborts the whole migration.
- [ ] The migration is idempotent on an already-migrated database or refuses to
  run again.
- [ ] A failed migration can be rolled back by restoring the backup.
- [ ] Migration does not make network requests.

### State and scheduling

- [ ] Config edit resets fetch state only when config changes.
- [ ] Migration preserves name, labels, folder, retention, and enabled/hidden
  state.
- [ ] Concurrent refresh and backfill.
- [ ] Source lock contention returns busy.
- [ ] Error/backoff classification.
- [ ] `last_success_at` only advances on success.
- [ ] Empty but successful page.
- [ ] Not-modified response.
- [ ] Scheduler interval floor.
- [ ] Manual refresh.
- [ ] Paused source.
- [ ] Deleted source mid-fetch.

### UI and API

- [ ] Missing `pipeline_templates` metadata.
- [ ] Invalid pipeline JSON.
- [ ] Validation errors shown without losing edits.
- [ ] Trace errors shown and redacted.
- [ ] Large trace payload capped.
- [ ] Existing pipeline source editing.
- [ ] Duplicate source.
- [ ] Config export/import uses the new pipeline format; old exports are
  rejected clearly.
- [ ] OPML import creates feed pipelines; OPML export finds them.
- [ ] MCP catalog creation with a pipeline template.
- [ ] No secrets in trace or logs.

### Performance and safety

- [ ] Large JSON payload memory use.
- [ ] Many expanded items.
- [ ] Many requests per fetch.
- [ ] Total deadline.
- [ ] Cancellation.
- [ ] Database write batching.
- [ ] Scheduler concurrency.
- [ ] Regex/URL/template input limits.
- [ ] Response and total byte budgets.

## 14. Acceptance criteria

- There is exactly one source engine: `pipeline`. The per-site adapters,
  `RecipeAdapter`, `recipes.rs`, and the old `source_kinds` catalog are gone.
- Every old source kind has a pipeline template and a migration mapping.
- The local database migrates in one transaction with all source IDs, items,
  reading state, channels, folders, credentials, interactions, and retention
  preserved.
- All 231 existing sources migrate to valid pipelines and refresh after the
  migration.
- Old kinds, configs, cursors, exports, and MCP payloads are not accepted by
  the new runtime.
- `scripts/check.sh` passes.
- The source dialog shows compact template chips, the pipeline editor,
  validation, and trace.
- No release, tag, or module-index update is made without an explicit request.

## 15. Open decisions

1. Should `pipeline` be the only user-facing kind?
   Recommendation: yes. `template` is metadata, not a second engine.
2. Should built-in templates store generated pipeline JSON or compile from
   params at runtime?
   Recommendation: store the expanded pipeline and optional params metadata;
   the pipeline is authoritative.
3. Should custom headers be allowed with an explicit non-secret allowlist?
   Recommendation: no in v1; add only if a real source requires it.
4. Should `expand` support nested expansion?
   Recommendation: no in v1.
5. Should `sample` be a generic step or a Wander-only sampler?
   Recommendation: make it a step; do not add a second engine.
6. Should high-water comparisons support dates?
   Recommendation: yes, but only explicit `compare: "date"`.
7. Should trace results be persisted?
   Recommendation: no; return them from the endpoint only.
8. What are the final limits?
   Recommendation: start conservative, measure live sources, then raise.
9. Should rank keep source-template semantics or reset learned state?
   Recommendation: keep interactions and reading state; use the new template
   metadata for source-kind features. Reset only if a feature becomes
   meaningless.
10. What version number marks the break?
    Recommendation: next minor while the module is unpublished; the CHANGELOG
    must call out the one-time migration and removed source kinds.

## 16. Task checklist

- [x] Create branch `pipeline-connector`.
- [x] Write implementation plan.
- [x] Commit plan revision.
- [x] Phase 1 primitives + schema columns + templates.
- [x] Phase 2 single-request pipeline + one engine.
- [x] Phase 3 cursors/backfill + HF/AniList.
- [x] Phase 4 hydration + HN.
- [x] Phase 5 filters/transforms/fallback + Steam/Civitai.
- [x] Phase 6 auth/resolve + YouTube/Twitch.
- [x] Phase 7 social protocols.
- [x] Phase 8 Wander sampler.
- [x] Phase 9 one-time DB migration and live audit.
- [x] Phase 10 cleanup; release/tag/module index pending explicit request.
- [x] Phase 11 guided pipeline editor.
