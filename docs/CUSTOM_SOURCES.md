# Custom JSON API sources

Feed has a declarative `json` source kind for public JSON APIs that do not need
OAuth or per-user credentials. The goal is to let a person (or their LLM)
research an API and add a source by changing a config, without rebuilding the
Rust sidecar.

Use the existing `rss` kind when the site already publishes RSS/Atom/JSON Feed:
it is more stable than scraping a private JSON shape. Use `json` when the site
has a documented public JSON endpoint and no feed.

## Config shape

```json
{
  "url": "https://api.example.com/items?limit=30",
  "mapping": {
    "items": "data",
    "id": "id",
    "title": "title",
    "url": "url",
    "title_template": "Post #{id}",
    "url_template": "https://example.com/posts/{id}",
    "published": "published_at",
    "author": "user.name",
    "author_url": "user.profile_url",
    "summary": "summary",
    "content": "body",
    "content_format": "auto",
    "tags": "tags",
    "tags_separator": " ",
    "language": "language",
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
    "sensitive_media_values": ["questionable", "explicit"],
    "next_url": "paging.next"
  }
}
```

Every mapping key except `items`, `sensitive_media`, and `next_url` has a
sensible default (`id`, `title`, `url`, `published_at`, `author`, `summary`,
`content`, `tags`, `media`, `score`, `comments`, `content_warning`). A minimal
config can therefore omit `mapping` entirely if the API already uses those
names.

## Paths

Paths are either:

- dot paths: `data.items`, `user.name`, `0` for an array index; or
- JSON Pointer paths: `/data/items`, `/user/name`.

`items` must resolve to an array. Omit `items` when the response root is the
array.

## Field behavior

| Key | Behavior |
| --- | --- |
| `id` | Stable external id. Falls back to the item URL. Items with neither are skipped. |
| `title` | Plain text; defaults to `(untitled)`. |
| `title_template` | Optional template such as `Post #{id}`. Takes precedence over `title`. |
| `url` | Absolute or relative; relative values resolve against the API URL. |
| `url_template` | Optional URL template such as `https://example.com/posts/{id}`. Takes precedence over `url`. |
| `published` | RFC 3339, RFC 2822, `YYYY-MM-DD`, `YYYY-MM-DD HH:MM:SS`, Unix seconds, or Unix milliseconds. |
| `summary` | Treated as HTML and sanitized. |
| `content` | Sanitized HTML or plain text. `content_format` can be `auto`, `html`, or `text`. |
| `tags` | Array of strings, or a separated string. `tags_separator` defaults to a comma. |
| `media` | Array of strings or objects. `media_url`, `media_preview`, `media_alt`, `media_width`, and `media_height` pick fields from each object. `media_url` is the larger reader image; `media_preview` is the list thumbnail. |
| `content_warning` | A textual warning; a string is used verbatim. |
| `sensitive_media` | Boolean, or a string field compared with `sensitive_media_values`; blurs media without adding warning text. |
| `sensitive_media_values` | Case-insensitive string values such as `questionable` or `explicit`. |
| `next_url` | Optional URL or path to the next older page. It is used only by the **Older** backfill action; scheduled polling always reads the first page, so new items cannot be missed. |

## Safety and failure behavior

- The URL and every media URL go through the same SSRF-safe client as every
  other source; private/loopback addresses and credentials are rejected.
- There is no scripting, custom method, or secret header support. This keeps
  the adapter declarative and prevents configs from becoming code.
- Responses are capped at 10 MB; item payloads above 64 KB are not retained as
  raw debugging data.
- A malformed mapping, non-array `items` path, or bad URL is shown as a source
  validation error in the add/edit form. A failing source is isolated, backed
  off, and visible in source health; it does not stop other sources.
- Use **Test** in the source form before saving. It fetches one page without
  writing items and shows a sample title.
- Backfill requires `next_url`; without it, the **Older** action refetches the
  first page.

## Adding a specialized adapter

Add a Rust adapter only when the source needs something the generic adapter
cannot express: signing, pagination that is not a next URL, a non-JSON format,
or domain-specific normalization. The generic adapter is the preferred path for
ordinary public JSON APIs.


## Image boards

Image-board APIs use the `json` kind and are configured locally with a field
mapping. Feed does not ship image-board presets. Follow the board's API terms
and respect its image hosting policy.

## Authenticated endpoints and politeness

The built-in source kinds are anonymous-first. A JSON source may include an
API key or user ID in its URL when the service requires one. That value is
stored in the source config in `feed.db` and will appear in database backups and
JSON exports; there is no encrypted secret store for source configs. Use a
dedicated key and rotate it if the database or an export is shared.

Keep the source interval conservative. For Gelbooru, use the documented DAPI
with your own API key/user ID, stay within their request limits, and do not
bypass the image CDN's hotlink protection. Gelbooru can be used as a
metadata/link source; image thumbnails are not fetched through a forged
`Referer`.

## Feed config transfers

The JSON mapping described here configures one source adapter. The
**Export config / Import config** dialogs use a separate `orqella-feed-config`
format that carries multiple source definitions plus channel rules, membership,
and folder paths. See the backup and size section of
[`DESIGN.md`](DESIGN.md) for that format and its validation rules.
