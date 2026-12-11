# Source setup guide

Feed has exactly one source engine: a declarative **pipeline**. A source config
contains a pipeline document, an optional template profile, and optional
parameters. Built-in templates are starting points and editor metadata; they do
not create a second engine.

The source editor is schema-driven and has no connector picker. The
**Example** menu loads a complete example pipeline from
`/api/v1/pipeline/editor-schema`; after that every step, mapping, condition,
pagination mode, limit, and output field is editable through guided controls.
Raw JSON is available only for import, export, and read-only inspection.

## Ground rules

- **Anonymous first.** Prefer a public read path that needs no account. A
  source that requires a login is in scope only when the app supports a local
  connection.
- **Official or documented APIs first.** RSS, Atom, and JSON Feed are the
  fallback. Do not scrape HTML, bypass a paywall, or use mirrors that exist to
  evade access controls.
- **One source is one configured stream.** One list, one feed URL, one author,
  one community, one channel, one repository, or one search query is one
  source.
- **Stay polite.** Respect the site's terms, documented rate limits, and
  `Retry-After`. Start with a conservative interval.
- **Keep secrets out of source configs.** Credentials are referenced by id.
  The secret value stays in the local connection store; pipeline configs
  never contain tokens, cookies, or passwords.
- **No custom code in configs.** A pipeline is a fixed sequence of safe steps:
  `http`, `feed`, `expand`, `resolve`, `transform`, `filter`, `map`,
  `fallback`, and `sample`. There is no scripting, expression language, or
  arbitrary header escape hatch.

## Start from an example

Start at **Sources + → New source** and load the closest example. Examples
prefill the editor; they do not lock the source to that example:

| Template | One source is... |
| --- | --- |
| `rss` | One RSS, Atom, or JSON Feed URL |
| `json` | One documented public JSON endpoint plus a field mapping |
| `lobsters` | Hottest, newest, or a tagged Lobsters feed |
| `github` | One repository release, tag, or commit feed |
| `arxiv` | One query or category set |
| `hackernews` | A list or an Algolia search |
| `huggingface` | Trending models/datasets/spaces or daily papers |
| `steam` | News for one Steam app |
| `civitai` | A public model-gallery query |
| `anilist` | New anime entries with backfill |
| `youtube` | One channel's uploads |
| `twitch` | One channel's live streams or videos |
| `bluesky` | One custom feed or author |
| `mastodon` | A hashtag, public timeline, trends, or account |
| `lemmy` | An instance or community listing |
| `piefed` | A PieFed instance, community, topic, or feed |
| `wander` | A sampled mix of discovery decks |
| OPML import/export | A subscriptions file, not an ingestion source |

Pipeline source config:

```json
{
  "pipeline": { "version": 1, "steps": [] },
  "template": "rss",
  "params": { "url": "https://example.com/feed.xml" },
  "credential_id": null
}
```

`pipeline` is authoritative. `template` only labels which example the source
started from; `params` is retained for migration and display. Editing any
pipeline field makes the source custom without losing the label. Source config
exports use this shape; the old per-kind config exports are rejected.

## Research checklist

Before creating a source, answer these questions from the site's official
documentation or a live request:

1. **What is the public endpoint?** Look for developer docs, an API reference,
   a `/feed`, `/rss`, `/atom.xml`, or JSON Feed link, or a `rel="alternate"`
   feed link in the site's HTML. Search for the site name plus "API" or "RSS"
   if the homepage does not advertise one.
2. **Does it require authentication?** If anonymous access returns `401`,
   `403`, or an empty body, do not work around it. Check whether the app has a
   supported local connection for that service, or choose a different public
   source.
3. **What is the list shape?** Identify the array of items, the stable item ID,
   the title, the canonical item URL, the publication time, the author, and any
   summary, content, tags, media, score, or comment fields.
4. **How does pagination work?** The `http` step can follow a next-page URL
   for the **Older** backfill action. Scheduled polling reads the first page
   only, so new items cannot be missed. A source that needs cursor headers or
   POST or cursor pagination needs a template whose pipeline declares it.
5. **What are the limits?** Read the rate-limit and attribution requirements.
   Choose an interval at or above the template's minimum and adjust it to the
   site's guidance.
6. **What does the item link open?** If the item has readable text or
   displayable media, Feed opens the reader. Link-only items open the original
   page. Do not add synthetic body text just to force the reader open.
7. **Is the source still healthy later?** Add it, use **Test** before saving,
   then check the source's health after the first scheduled refresh.

## Generic JSON API sources

Feed has a declarative `json` pipeline template for public JSON APIs that do
not need OAuth or per-user credentials. Use `rss` when the site already
publishes RSS/Atom/JSON Feed; it is more stable than a private JSON shape. Use
`json` when the site has a documented public JSON endpoint and no feed.

### Template params

```json
{
  "template": "json",
  "params": {
    "url": "https://api.example.com/items?limit=30",
    "mapping": {
    "items": "data",
    "id": "id",
    "title": "title",
    "url": "url",
    "url_fallback": "permalink",
    "title_template": "Post #{id}",
    "url_template": "https://example.com/posts/{id}",
    "published": "published_at",
    "author": "user.name",
    "author_url": "user.profile_url",
    "author_url_template": "https://example.com/~{user.name}",
    "summary": "summary",
    "content": "body",
    "content_format": "auto",
    "tags": "tags",
    "tags_separator": " ",
    "language": "language",
    "default_language": "en",
    "media": "images",
    "media_url": "file_url",
    "media_preview": "preview_url",
    "media_alt": "alt",
    "media_width": "width",
    "media_height": "height",
    "score": "score",
    "comments": "comments",
    "content_warning": "content_warning",
    "sensitive_media": "rating",
    "sensitive_media_values": ["flagged"],
      "next_url": "paging.next"
    }
  }
}
```

Every mapping key except `items`, `sensitive_media`, and `next_url` has a
sensible default (`id`, `title`, `url`, `published_at`, `author`, `summary`,
`content`, `tags`, `media`, `score`, `comments`, `content_warning`). A minimal
config can therefore omit `mapping` entirely if the API already uses those
names.

### Paths

Paths are either:

- dot paths: `data.items`, `user.name`, `0` for an array index; or
- JSON Pointer paths: `/data/items`, `/user/name`.

`items` must resolve to an array, or to one object when `items` is omitted.

### Field behavior

| Key | Behavior |
| --- | --- |
| `id` | Stable external id. Falls back to the item URL. Items with neither are skipped. |
| `title` | Plain text; defaults to `(untitled)`. |
| `title_template` | Optional template such as `Post #{id}`. Takes precedence over `title`. |
| `url` | Absolute or relative; relative values resolve against the API URL. |
| `url_fallback` | Optional second URL path used when `url` is empty. |
| `url_template` | Optional URL template such as `https://example.com/posts/{id}`. Takes precedence over `url` and `url_fallback`. |
| `published` | RFC 3339, RFC 2822, `YYYY-MM-DD`, `YYYY-MM-DD HH:MM:SS`, Unix seconds, or Unix milliseconds. |
| `author` | Optional author display name. |
| `author_url` | Optional profile URL; relative values resolve against the API URL. |
| `author_url_template` | Optional profile URL template using item fields, such as `https://example.com/~{user.name}`. |
| `summary` | Treated as HTML and sanitized. |
| `content` | Sanitized HTML or plain text. `content_format` can be `auto`, `html`, or `text`. |
| `tags` | Array of strings, or a separated string. `tags_separator` defaults to a comma. |
| `language` | Optional language path from the item. |
| `default_language` | Optional language fallback when the item has no language field. |
| `media` | Array of strings or objects. `media_url`, `media_preview`, `media_alt`, `media_width`, and `media_height` pick fields from each object. `media_url` is the larger reader image; `media_preview` is the list thumbnail. |
| `content_warning` | A textual warning; a string is used verbatim. |
| `sensitive_media` | Boolean, or a string field compared with `sensitive_media_values`; marks media as sensitive without adding warning text. |
| `sensitive_media_values` | Case-insensitive values from the API's own rating field. Use the values the API actually returns. |
| `next_url` | Optional URL or path to the next older page. It is used only by the **Older** backfill action. |

### Safety and failure behavior

- The URL and every media URL go through the same SSRF-safe client as every
  other source; private/loopback addresses and credentials are rejected.
- There is no scripting, custom method, or secret header support. This keeps
  the pipeline declarative and prevents configs from becoming code.
- Responses are capped at 10 MB; item payloads above 64 KB are not retained as
  raw debugging data.
- A malformed mapping, non-array `items` path, or bad URL is shown as a source
  validation error in the add/edit form. A failing source is isolated, backed
  off, and visible in source health; it does not stop other sources.
- Use **Test** in the source form before saving. It fetches one page without
  writing items and shows a sample title.
- Backfill requires `next_url`; without it, the **Older** action refetches the
  first page.
- Some APIs return a wrapper object around the list, a numeric timestamp, or
  relative URLs. Use the mapping keys above instead of writing a custom parser.

## Authenticated endpoints

Built-in templates are anonymous-first. Authenticated reads use a local
**connection** created under **Sources → Connections**, not a secret in the
pipeline. Connection kinds are:

| Kind | What it stores | Default injection |
| --- | --- | --- |
| `token` | Bearer token | `Authorization: Bearer ...` |
| `api_key` | API key | `X-API-Key` header |
| `basic` | Username + password | `Authorization: Basic ...` |
| `twitch` | Twitch app Client ID/Secret | refreshed app token + `Client-Id` |
| `youtube` | YouTube Data API key | `key` query parameter |

Reference a connection from an auth step:

```json
{
  "type": "http",
  "id": "page",
  "url": "https://example.com/api",
  "auth": { "credential": "connection-id" }
}
```

An auth step may override the injection:

```json
"auth": { "credential": "connection-id", "inject": "query", "name": "api_key" }
```

Leave `credential` empty to use the source-level `credential_id`. Leave
`inject` or `name` empty to use the connection's saved defaults. The pipeline
format has no provider enum, so one connection can be reused by any source.

Connections are stored in the local database and are never written into
`module.toml`, source configs, or the page bundle. For sources where the service
requires a key in the URL itself, prefer a connection plus a query injection.
If you must embed a value in a URL, it will appear in database backups and JSON
exports; use a dedicated key and rotate it if either is shared.

## Rate limits, attribution, and terms

- Read the site's API terms and attribution requirements before adding it.
- Start with the template's default interval or the site's documented minimum,
  whichever is more conservative.
- The scheduler spaces requests to the same host across sources, honors
  `Retry-After`, and backs off failing sources. Do not add many copies of the
  same query to work around a limit.
- Prefer linking to the original page over copying full article bodies when the
  site's terms require it.
- Do not bypass hotlink protection, signed URLs, or a paywall. Media URLs that
  the sidecar cannot fetch safely are dropped.

## Adding a pipeline template

Add a template only when a source needs a documented public read path that the
existing templates cannot express. A template is a builder function that
returns the fixed pipeline steps; it is not a new runtime engine.

Use the existing step vocabulary:

- `http` for GET/POST JSON or text endpoints, with connection auth injection;
- `feed` for RSS, Atom, or JSON Feed;
- `expand` for bounded item hydration;
- `resolve` for one-time IDs and channel lookups;
- `transform` for fixed named transforms;
- `filter` for raw JSON conditions;
- `map` for the shared item mapping;
- `fallback` for explicit trigger-based alternatives; and
- `sample` for deterministic deck sampling.

Templates live in `backend/src/pipeline/templates.rs`, have a recorded fixture
test, and are validated through the same builder used by the add-source dialog
and migration tool. Do not add arbitrary code, custom headers, or a generic
"fetch this URL" step.

## AI agents and MCP

Feed is designed so a user can ask their AI agent to add a source without
knowing the pipeline format. The agent should:

1. Call `module_feed_state` to see existing sources, folders, and credentials.
2. Call `module_feed_catalog`. It returns the complete editor schema, every
   step and mapping field, the transform and condition vocabularies, a
   `pipeline_contract` with the ordering and reference rules, and complete
   example pipelines.
3. Copy the closest `pipeline_examples[].pipeline` and change only the URL,
   query, extraction, and mapping paths for the target site. Do not invent a
   connector or a new engine.
4. Send `kind: "pipeline"` with
   `config: { "pipeline": ..., "template": null, "params": {} }` to
   `module_feed_create_source`. A built-in template id plus params is also
   accepted for the common examples.
5. If creation fails with `invalid_config`, fix the field named in the message
   and retry. Call `module_feed_state` to confirm the source.
6. Use `module_feed_add_sources_to_channel` or
   `module_feed_create_channel` to place the source in a channel.

The catalog is the source of truth. It includes the rules an agent needs:
steps run in order, references must point to earlier step ids,
`{path}` is a template token, the final step must be `map`, `feed`,
`fallback`, or `sample`, nested `expand` is not supported, and configs must
never contain secrets. Auth uses saved connection ids; credentials never go in the pipeline.

A minimal source call looks like:

```json
{
  "kind": "pipeline",
  "name": "Example JSON API",
  "config": {
    "pipeline": {
      "version": 1,
      "steps": [
        { "type": "http", "id": "page", "url": "https://example.com/api" },
        {
          "type": "map",
          "id": "items",
          "from": "page",
          "mapping": { "id": "id", "title": "title", "url": "url" }
        }
      ]
    },
    "template": null,
    "params": {}
  },
  "labels": ["api"],
  "interval_seconds": 1800
}
```

## Feed config transfers

A pipeline config can use the `json` template with a `mapping` param. The
**Export config / Import config** dialogs use a separate
`orqella-feed-config` format
that carries pipeline source configs plus channel rules, membership, and
folder paths. Old per-kind exports are rejected. See the backup and size
section of [`DESIGN.md`](DESIGN.md) for
that format and its validation rules.

## Troubleshooting

- **Validation error:** check that `items` is an array, the URL is absolute, and
  every templated field resolves.
- **Test shows an empty sample:** the endpoint may return a wrapper object, an
  empty page, or require auth. Try the URL with `curl` and inspect the shape.
- **Source health shows `401`/`403`:** the source is not anonymously readable.
  Use a supported local connection or choose another public source.
- **Source health shows `429`:** wait for the cooldown, then increase the
  interval. Do not add duplicate sources to increase throughput.
- **Only the first page keeps appearing:** scheduled polling is intentionally
  first-page-only. Use **Older** to backfill when `next_url` is configured.
- **Items open externally instead of the reader:** the source supplied no
  readable text and no displayable media. That is expected for link-only items
  and for video items whose API only returns a poster image.
