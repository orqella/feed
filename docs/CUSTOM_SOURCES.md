# Source setup guide

Feed reads public sources through **connectors** and **recipes**. A connector
is the engine that speaks a protocol or handles a special API (feeds, JSON,
AT Protocol, ActivityPub, video, discovery). A recipe is the source definition
shown in the app: its fields, defaults, request/mapping, labels, and limits.
The add-source dialog starts with clickable examples and keeps a connector
selector for building a source by hand, so the catalog does not expose every
implementation detail as a separate "kind."

This guide is for adding a source, including when a person or their AI agent
has to research a new site. It intentionally does not keep a list of
recommended sources; the app catalog is authoritative for recipes, fields,
defaults, auth requirements, interval floors, and documentation links.

Use this guide with web search or the site's own developer documentation. The
goal is to find a public, documented read path and express it as a recipe
without adding code. Add a connector only when the source needs a protocol,
auth flow, pagination, or normalization that the existing connectors cannot
express.

## Ground rules

- **Anonymous first.** Prefer a public read path that needs no account. A
  source that requires a login is in scope only when the app already supports a
  local connection for that kind.
- **Official or documented APIs first.** RSS, Atom, and JSON Feed are the
  fallback. Do not scrape HTML, bypass a paywall, or use mirrors that exist to
  evade access controls.
- **One source is one configured stream.** One list, one feed URL, one author,
  one community, one channel, one repository, or one search query is one
  source. This keeps config, rate limits, health, and deletion understandable.
- **Stay polite.** Respect the site's terms, documented rate limits, and
  `Retry-After`. Start with a conservative interval; the scheduler spaces
  requests to the same host across sources, but it cannot fix an impolite
  configuration.
- **Keep secrets out of source configs when possible.** A source config may
  contain an API key or user ID in the URL. It is stored in `feed.db`, appears
  in database backups and JSON exports, and is not encrypted. Use a dedicated
  key, rotate it if the database is shared, and never put a cookie, password,
  or private token in a source config.
- **No custom code in configs.** The JSON connector is declarative: it has no
  scripting, custom HTTP method, custom headers, or secret header support.

## Choose a source recipe

Start at **Sources + → New source**. Click an example to prefill the form, or
choose a connector to build the request by hand. The connector shows its
required fields, optional fields, auth type, and defaults. Pick the closest
shape:

| If the source is... | One source is... | Typical configuration |
| --- | --- | --- |
| A public link list or search result | One list, tag, or query | List/feed choice and an optional query |
| A syndicated feed | One RSS, Atom, or JSON Feed URL | The feed URL |
| A documented public JSON API | One endpoint plus a field mapping | URL and mapping, or the minimal default field names |
| A federated social feed | One feed URI, author, hashtag, community, or public timeline | Instance/feed URI, mode, filter |
| A public community link aggregator | One community or topic | Instance, community/topic, sort |
| A video or channel feed | One channel or creator | Channel URL, handle, or numeric ID; optional provider API key |
| Repository updates | One repository and one feed type | Repository, release/tag/commit choice, optional branch |
| App or game news | One app ID | App ID and optional language/feed filter |
| An academic or research search | One query or category set | Query and result limit |
| A media or model gallery query | One query, sort, or tag | Site, sort, period, type/tag, limit |
| Discovery sampling | One set of decks | Deck selection, samples per deck, language |
| OPML import/export | A subscriptions file | Not an ingestion source |

When automating source creation, read the catalog returned by the backend.
Recipes carry a `connector` for the engine; `source_examples` returns prefilled
configs for the clickable examples. Do not guess a recipe name or a required
field. The recipe fields in the add-source form are the stable public
configuration; connector details are not.

## Research checklist

Before creating a source, answer these questions from the site's official
documentation or a live request:

1. **What is the public endpoint?** Look for developer docs, an API reference,
   a `/feed`, `/rss`, `/atom.xml`, or JSON Feed link, or a `rel="alternate"`
   feed link in the site's HTML. Search for the site name plus "API" or "RSS"
   if the homepage does not advertise one.
2. **Does it require authentication?** If anonymous access returns `401`,
   `403`, or an empty body, do not work around it. Check whether the app has a
   supported local connection for that kind, or choose a different public
   source.
3. **What is the list shape?** Identify the array of items, the stable item ID,
   the title, the canonical item URL, the publication time, the author, and any
   summary, content, tags, media, score, or comment fields.
4. **How does pagination work?** The HTTP connector can follow a next-page URL
   for the **Older** backfill action. Scheduled polling reads the first page
   only, so new items cannot be missed. A source that needs cursor headers or
   POST pagination needs a recipe with a connector that supports it.
5. **What are the limits?** Read the rate-limit and attribution requirements.
   Choose an interval at or above the kind's minimum and adjust it to the
   site's guidance.
6. **What does the item link open?** If the item has readable text or
   displayable media, Feed opens the reader. Link-only items open the original
   page. Do not add synthetic body text just to force the reader open.
7. **Is the source still healthy later?** Add it, use **Test** before saving,
   then check the source's health after the first scheduled refresh.

## Generic JSON API sources

Feed has a declarative Custom JSON API recipe for public JSON APIs that do not
need OAuth or per-user credentials. Use `rss` when the site already publishes
RSS/Atom/JSON Feed; it is more stable than a private JSON shape. Use `json` when
the site has a documented public JSON endpoint and no feed.

### Config shape

```json
{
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

`items` must resolve to an array. Omit `items` when the response root is the
array.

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
  the connector declarative and prevents configs from becoming code.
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

Built-in connectors are anonymous-first. Some source families support a
local app connection for authenticated reads; configure those under
**Sources → Connections**, not in the JSON mapping. The credential is kept in
the local database and is never written into `module.toml` or the page bundle.

For generic JSON sources, an API key or user ID may be included in the URL when
the service requires one. That value is stored in the source config in
`feed.db` and will appear in database backups and JSON exports; there is no
encrypted secret store for source configs. Use a dedicated key and rotate it if
the database or an export is shared.

## Rate limits, attribution, and terms

- Read the site's API terms and attribution requirements before adding it.
- Start with the kind's default interval or the site's documented minimum,
  whichever is more conservative.
- The scheduler spaces requests to the same host across sources, honors
  `Retry-After`, and backs off failing sources. Do not add many copies of the
  same query to work around a limit.
- Prefer linking to the original page over copying full article bodies when the
  site's terms require it.
- Do not bypass hotlink protection, signed URLs, or a paywall. Media URLs that
  the sidecar cannot fetch safely are dropped.

## Adding a connector or recipe

Add a connector only when the source needs something the existing connectors
cannot express:

- a non-JSON or non-HTTP format;
- signing, OAuth, or a required custom header;
- pagination that is not a next-page URL;
- a POST or GraphQL request; or
- domain-specific normalization that cannot be expressed as a field mapping.

The HTTP connector is the preferred path for ordinary public JSON APIs. Add a
recipe for a source definition; add a connector only for a new protocol or a
normalization step that cannot be expressed declaratively. A new connector
should have a catalog recipe, a recorded fixture test, and a note in this guide
only if its behavior is non-obvious. Do not add a generic "fetch this URL"
connector outside the feed family.

Curated examples live in `recipes::examples()` and are validated against their
connectors in tests. The add-source dialog shows those examples above the
connector selector.

## Feed config transfers

The JSON mapping described here configures one recipe on the HTTP connector.
The **Export config / Import config** dialogs use a separate
`orqella-feed-config` format
that carries multiple source definitions plus channel rules, membership, and
folder paths. See the backup and size section of [`DESIGN.md`](DESIGN.md) for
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
