# Declarative Connector Pipelines — Implementation Plan

Status: proposed  
Branch: `pipeline-connector`  
Base: `b74849f` (`Make source examples compact and connector-first`)  
Target: Feed `0.31.0`, unreleased until explicitly requested

## 1. Goal

Replace the remaining site-specific connector modules with one general
**pipeline** connector. A pipeline is a declarative sequence of fixed steps:
fetch, resolve, expand, filter, map, fall back. It is not a scripting language.
It has no loops, expressions, arbitrary headers, or arbitrary code.

The end state:

- One engine understands HTTP, JSON, HTML extraction, pagination, hydration,
  filtering, mapping, fallback, and provider auth.
- Recipes remain the user-facing source definitions and continue to store only
  the fields a person edits.
- Existing source kinds and configs keep working. No database migration is
  required.
- Site-specific Rust connectors are either deleted or reduced to thin
  compatibility wrappers.
- A new `pipeline` source kind exposes the full declarative surface for
  advanced users, with JSON validation and a trace/test view.

## 2. Non-goals

- Arbitrary JavaScript, Lua, or expression evaluation in source configs.
- User-supplied executable code, WASM plugins, or dynamic linking.
- Custom HTTP methods beyond `GET` and `POST`.
- Arbitrary secrets or secret-bearing headers in pipeline JSON.
- Bypassing the existing SSRF-safe HTTP client, redirect policy, response caps,
  sanitizer, or normalization pipeline.
- Reworking ranking, channels, retention, folders, or reading state.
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
  kind + config
      |
      v
recipe registry
  builds connector id + connector config
      |
      v
pipeline connector
  validate schema -> resolve variables -> run steps -> paginate -> map -> FetchResult
      |
      +--> safe HTTP client
      +--> auth manager (provider token/key)
      +--> fixed transforms (language, media, dates, HTML)
      +--> normalize::prepare (unchanged)
```

### 4.1 Source model

- Existing source rows keep their `kind` and config shape.
- Recipe adapters for migrated kinds build a pipeline config from the existing
  user fields, then delegate to the pipeline connector.
- A new `pipeline` kind accepts `{ "pipeline": { ... } }` directly.
- `sources.cursor_json` and `sources.backfill_cursor_json` remain the state
  store.
- `sources.etag` and `sources.last_modified` remain HTTP cache state.

### 4.2 Proposed modules

```text
backend/src/pipeline/
  mod.rs          schema types, PipelineAdapter, validation entry points
  schema.rs       serde types and version checks
  path.rs         dotted paths and JSON Pointer resolution
  template.rs     variable substitution and escaping
  steps.rs        http / expand / resolve / filter / map / fallback / sample
  pagination.rs   none / next_url / cursor / page / date / link_header / high_water
  mapping.rs      shared field mapping extracted from json_api.rs
  filters.rs      fixed condition operators
  transforms.rs   fixed named transforms
  trace.rs        redacted step trace for test/debug
  limits.rs       step/request/fan-out/response/item budgets
```

`backend/src/adapters/pipeline.rs` remains a thin `Adapter` implementation so
the registry and ingest layer do not depend on pipeline internals.

### 4.3 Shared primitives to extract

- Mapping code currently inside `adapters/json_api.rs`.
- URL host validation and relative URL resolution.
- Date parsing/formatting helpers.
- Language detection wrapper around `whatlang`.
- Media filtering helpers.
- Request rate limiting currently owned by `IngestService`; move the limiter
  into a shared module and pass it through `FetchContext` so a pipeline can
  space requests across multiple hosts.

### 4.4 Interfaces that must change

- `Adapter::credential_provider` and `Adapter::supports_backfill` become
  config-aware, or recipes declare those values explicitly.
- `FetchContext` gains the shared request limiter.
- `HttpResponse` exposes an allowlisted `Link` value for pagination.
- `SafeClient` can POST JSON with caller-provided allowlisted headers.
- `SourceView` exposes computed `supports_backfill`.
- The UI's preferred-connector-kind map includes `pipeline`.
- `catalog.rs` adds the `pipeline` kind, field metadata, and pipeline examples.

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

- `config.*` — the recipe's user config.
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
  "auth": { "provider": "twitch", "inject": "bearer" },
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

Wander is the main user. If this becomes too specific, keep Wander as a
dedicated sampler connector and exclude it from the general engine.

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

Validation rejects oversized cursors (for example over 8 KB). Existing
connector cursor shapes must be accepted during migration and converted on the
first successful fetch.

## 7. Mapping contract

Start from the existing mapping fields and add:

- `dedupe_url` — canonical URL for cross-source grouping.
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

Pipeline auth references a provider, never a secret:

```json
"auth": {
  "provider": "twitch",
  "credential": "{config.credential_id}",
  "inject": "bearer"
}
```

Supported providers remain `twitch` and `youtube`.

- `twitch`: bearer token from the app credential.
- `youtube`: API key returned by the provider, injected as a query parameter.
- A missing or deleted credential is a validation error, not a 401 loop.
- Trace output redacts tokens, keys, authorization values, and credential ids.
- A pipeline cannot read the secret JSON directly.

Twitch and YouTube become pipelines with `resolve` steps:

- Twitch: login -> user ID -> streams/videos/users.
- YouTube: handle/URL -> `UC...` ID -> RSS or Data API.

## 9. Runtime integration

- `PipelineAdapter::validate` parses and validates the schema, resolves static
  templates, validates every URL with the same SSRF rules, and returns the
  primary host for the ingest limiter.
- At most one auth provider is allowed per pipeline in v1. The provider must
  match the source's top-level `credential_id` when one is present.
- `Adapter::credential_provider` and `Adapter::supports_backfill` are currently
  config-independent. Pipeline-backed recipes need both to depend on config.
  Change them to accept the source config, or add recipe-level provider and
  backfill declarations. Update `validate_source_credential` and the ingest
  backfill gate accordingly.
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

- Add `pipeline` source kind:
  - label: `Pipeline (advanced)`
  - family: `Web APIs`
  - fields: `pipeline` (JSON), optional `url` for quick validation,
    optional `credential_id` when the pipeline uses auth
  - backfill: true when the pipeline declares it
  - docs: link to this plan and `CUSTOM_SOURCES.md`
- Existing recipes keep their current labels, fields, and examples.
- Update the connector selector's preferred-kind map: the preferred generic
  kind for the `pipeline` connector is `pipeline`, not whichever recipe happens
  to be encountered first.
- Limit `source_examples` pipeline payloads to a sane size so `/api/v1/meta`
  stays small.
- Add pipeline examples for HN, HF daily papers, AniList, Steam, Civitai,
  Bluesky, Mastodon, Lemmy, PieFed, YouTube, and Twitch.
- `source_examples` may carry either simple recipe configs or full pipeline
  configs.

### 10.2 Source dialog

- Keep compact example chips.
- Built-in recipes continue to show only their simple fields.
- Add a collapsed **Show pipeline** disclosure for pipeline-backed recipes.
  Read-only unless the source kind is `pipeline`.
- For `pipeline`, show a JSON editor with inline validation and **Validate**
  / **Trace** actions.
- Trace shows each step: id, status, request host/method, response status,
  item count, cursor before/after, warnings, and the first 3 mapped items.
- Never render tokens, raw auth headers, or credential secrets in the trace.

### 10.3 API

Keep the existing endpoints. Add:

- `POST /api/v1/sources/pipeline/validate`
  - body: `{ "pipeline": {...}, "config": {...} }`
  - no network
  - returns normalized config summary and errors
- `POST /api/v1/sources/pipeline/trace`
  - body: same, optional `cursor`, `backfill`, `max_items`
  - runs one fetch with a short budget
  - returns redacted trace and up to N mapped items
- `/api/v1/meta` includes the pipeline kind and pipeline examples.
- MCP catalog exposes the same fields and examples.

Secrets never leave the auth manager. Trace responses must be structurally
redacted, not filtered by string matching.

## 11. Migration plan

Every phase lands behind the existing kind ids, so source rows do not change.

### Phase 0 — plan and branch

- [x] Create `pipeline-connector`.
- [x] Write this plan.
- [ ] Commit the plan on the branch.

### Phase 1 — schema and primitives

- [ ] Add `pipeline` module skeleton and schema types.
- [ ] Implement dotted path and JSON Pointer resolution.
- [ ] Implement template parsing/substitution and escaping.
- [ ] Implement fixed filter operators.
- [ ] Implement fixed transform registry.
- [ ] Extract shared mapping from `json_api.rs`.
- [ ] Extract the per-host request limiter into a shared module.
- [ ] Extend the safe client for allowlisted POST headers and `Link` capture.
- [ ] Add request/deadline budget helpers.
- [ ] Unit tests for all primitives.
- [ ] No network and no catalog changes yet.

### Phase 2 — single-request pipeline

- [ ] `http` step with GET/POST, JSON/text/HTML parsing.
- [ ] `feed` step that reuses the RSS/Atom/JSON Feed adapter.
- [ ] `map` step and final-item collection.
- [ ] `pagination: none` and `next_url`.
- [ ] `PipelineAdapter` and `pipeline` kind registration as a direct adapter
  (or a pass-through recipe).
- [ ] Config-dependent `credential_provider` / `supports_backfill` trait
  changes and computed `SourceView` capability.
- [ ] Validation endpoint and trace endpoint skeleton.
- [ ] Fixture tests for generic JSON and feed-shaped payloads.

### Phase 3 — cursors and backfill

- [ ] `cursor`, `page`, `date`, `link_header`, and `high_water` pagination.
- [ ] Cursor versioning and old-cursor compatibility hooks.
- [ ] Backfill isolation and stop conditions.
- [ ] Migrate Hugging Face.
- [ ] Migrate AniList.
- [ ] Parity tests against the old connectors.

### Phase 4 — hydration

- [ ] `expand` step with concurrency, item cap, partial failures, and warnings.
- [ ] Migrate Hacker News.
- [ ] Parity tests for list and search modes.

### Phase 5 — filters, transforms, fallback

- [ ] Language detection and filtering transform.
- [ ] Media filtering transform.
- [ ] Fixed transforms needed by Steam and Civitai.
- [ ] `fallback` step with explicit trigger reasons.
- [ ] Migrate Steam.
- [ ] Migrate Civitai.
- [ ] Parity tests for language, media, and fallback behavior.

### Phase 6 — auth and resolution

- [ ] Wire the shared rate limiter through `FetchContext`.
- [ ] Auth injection and redaction.
- [ ] `resolve` step for JSON, regex, and URL parts.
- [ ] Migrate YouTube.
- [ ] Migrate Twitch.
- [ ] Parity tests for credential presence/absence and token refresh.

### Phase 7 — social protocols

- [ ] AT Protocol mapping transform for Bluesky.
- [ ] ActivityPub/Mastodon/Lemmy/PieFed mapping transforms.
- [ ] Link-header and cursor pagination for social feeds.
- [ ] Community/feed ID resolution where needed.
- [ ] Migrate Bluesky, Mastodon, Lemmy, and PieFed.
- [ ] Parity tests for content warnings, author handle normalization, and media.

### Phase 8 — sampler

- [ ] Decide whether Wander becomes a `sample` step or remains a dedicated
  connector.
- [ ] Preserve deck selection, samples per deck, language, and dedupe behavior.
- [ ] Make sampling deterministic in tests and avoid duplicate items across
  decks.

### Phase 9 — cleanup and release

- [ ] Delete migrated site-specific connectors once parity is green.
- [ ] Keep `feed` (RSS) and any deliberate sampler connector.
- [ ] Update `docs/CUSTOM_SOURCES.md`, `docs/DESIGN.md`, README, and CHANGELOG.
- [ ] Run `scripts/check.sh`.
- [ ] Dev-install and audit all 231 existing sources.
- [ ] Do not release, tag, or update the module index until requested.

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

### Fixture and parity

For every migrated connector:

1. Keep the old connector's fixtures.
2. Run the old adapter and the pipeline against the same fixture.
3. Compare `NormalizedItem` fields, item order, tags, media, cursor, and
   warnings.
4. Run scheduled, backfill, empty-page, and error fixtures.

Parity is a gate: do not delete an old connector until its pipeline matches.

### Integration

- Mock HTTP server or injectable client for multi-step requests.
- 304, 401/403, 404, 429, 5xx, timeout, oversized response, redirect.
- Partial `expand` failures.
- Fallback trigger and non-trigger cases.
- Credential present/absent/expired.
- Concurrent refresh and backfill with the source lock.

### Security

- SSRF: loopback, private, link-local, multicast, cloud metadata, redirects.
- Header injection and CRLF in templates.
- Template injection: substituted values never re-expand.
- Secret leakage in trace, logs, errors, and raw JSON.
- Oversized responses, decompression bombs, huge arrays, regex denial of
  service, fan-out exhaustion.
- GraphQL/JSON body is encoded as data; variables cannot inject query text.

### UI and live smoke

- Compact example chips, no inner scroll.
- Pipeline JSON validation and trace.
- Show pipeline disclosure for built-in recipes.
- Existing source edit preserves kind, fields, name, labels, folder, and
  retention.
- Live test one source per kind and refresh all ported sources.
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
- [ ] Old recipe config passed to a pipeline-backed kind.
- [ ] Unknown source kind after an upgrade/downgrade.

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
- [ ] Old cursor shape from the previous connector implementation.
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

### State and scheduling

- [ ] Config edit resets fetch state only when config changes.
- [ ] Source kind migration preserves name, labels, folder, retention, and
  enabled/hidden state.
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

- [ ] Old backend without pipeline support.
- [ ] Missing `source_examples`.
- [ ] Invalid pipeline JSON.
- [ ] Validation errors shown without losing edits.
- [ ] Trace errors shown and redacted.
- [ ] Large trace payload capped.
- [ ] Existing recipe source editing.
- [ ] Duplicate source.
- [ ] Config export/import with pipeline configs.
- [ ] MCP catalog creation with a pipeline.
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

- One pipeline connector can express every source currently handled by a
  site-specific connector except deliberate protocol/auth primitives and,
  if chosen, Wander.
- Every migrated connector has a parity test against the old implementation.
- Existing source kinds, configs, cursors, and reading state continue to work
  without a database migration.
- `scripts/check.sh` passes.
- The source dialog keeps compact example chips and offers a pipeline JSON
  editor, validation, and trace for advanced users.
- A copied live database with 231 sources round-trips and refreshes.
- No release, tag, or module-index update is made without an explicit request.

## 15. Open decisions

1. Should `pipeline` be a user-facing kind or only an internal engine?
   Recommendation: both.
2. Should built-in recipes store generated pipeline JSON or compile it at
   runtime?
   Recommendation: compile from user fields; store only user config.
3. Should custom headers be allowed with an explicit non-secret allowlist?
   Recommendation: no in v1; add only if a real source requires it.
4. Should `expand` support nested expansion?
   Recommendation: no in v1.
5. Should `sample` be a generic step or a Wander-only connector?
   Recommendation: start Wander-only; generalize only if another source needs
   it.
6. Should high-water comparisons support dates?
   Recommendation: yes, but only explicit `compare: "date"`.
7. Should trace results be persisted?
   Recommendation: no; return them from the endpoint only.
8. What are the final limits?
   Recommendation: start conservative, measure live sources, then raise.

## 16. Task checklist

- [x] Create branch `pipeline-connector`.
- [x] Write implementation plan.
- [ ] Commit plan.
- [ ] Phase 1 primitives.
- [ ] Phase 2 single-request pipeline.
- [ ] Phase 3 cursors/backfill + HF/AniList.
- [ ] Phase 4 hydration + HN.
- [ ] Phase 5 filters/transforms/fallback + Steam/Civitai.
- [ ] Phase 6 auth/resolve + YouTube/Twitch.
- [ ] Phase 7 social protocols.
- [ ] Phase 8 Wander decision.
- [ ] Phase 9 cleanup, docs, live audit, requested release.
