# Sources

This is the adapter research for Feed. It records what each free service
actually exposes, what authentication it needs, what the rate limits are, and
what will break. Endpoints marked **verified** were checked live. All summary
kinds are implemented as of v0.24.0; later sections keep the research notes and
any deliberate follow-ups.

## Ground rules

- **Anonymous first.** A source is eligible for v1 only if its public read path
  works without an account. Authenticated timelines are a separate phase.
- **Official or documented APIs first.** RSS/Atom feeds are the fallback. No
  HTML scraping, no Nitter-style mirrors, no paywall/login bypass.
- **One source = one configured stream.** A Lemmy community, an arXiv query, a
  Steam app, a YouTube channel, and an RSS URL are each one source. This keeps
  config, rate limits, health, and deletion understandable.
- **Conditional requests** (`ETag`/`Last-Modified`) wherever the server
  supports them. The adapter reports whether it used them.
- **Per-host limits** are enforced by the scheduler, not just by sleeping in
  the adapter. Requests to one host are spaced across sources (750 ms
  scheduled, 2 s manual/backfill), so many channels from the same service do
  not burst it. A 429 cools down the whole host for the `Retry-After` window
  (60 s floor, 1 h cap). The defaults below are conservative starting points,
  not contractual quotas.
- **Fixtures over live calls in tests.** Record representative responses and
  parse them offline. A nightly/manual smoke test may hit live endpoints, but
  CI must not depend on them.
- **A descriptive User-Agent** identifies Feed and its version. No secrets.

## Summary

| Kind | One source is | Public endpoint (primary) | Auth | Default interval | Phase |
| --- | --- | --- | --- | --- | --- |
| `hackernews` | HN list or search | `hacker-news.firebaseio.com/v0/...` + Algolia | none | 5 min | 1 |
| `lobsters` | Hottest/newest/tag | `lobste.rs/*.json` | none | 10 min | 1 |
| `rss` | One RSS/Atom/JSON Feed URL | any feed URL | none | 30 min | 1 |
| `json` | One public JSON API + field mapping | any JSON endpoint | none | 30 min | 1 |
| `bluesky` | Custom feed or author feed | `public.api.bsky.app/xrpc/...` | none | 10 min | 2 |
| `mastodon` | Instance + tag/public/trends | `/api/v1/timelines/...` | none* | 15 min | 2 |
| `lemmy` | Instance + community | `/api/v3/post/list` | none | 15 min | 2 |
| `piefed` | Instance + community/topic | `/api/alpha/post/list` | none | 15 min | 2 |
| `steam` | One app ID | `api.steampowered.com/ISteamNews/...` | none | 30 min | 3 |
| `civitai` | Trending models | `civitai.com/api/v1/models` | none | 60 min | 1 |
| `arxiv` | One query/category set | `export.arxiv.org/api/query` | none | 24 h | 3 |
| `huggingface` | Models/datasets/spaces/papers | `huggingface.co/api/...` | none | 60 min | 3 |
| `youtube` | One channel | `youtube.com/feeds/videos.xml` or YouTube Data API | optional key | 60 min | 3 |
| `github` | One repo + feed type | `github.com/{owner}/{repo}/releases.atom` | none | 60 min | 3 |
| `wander` | Random discovery sampler | indieblog.page, Wikipedia, Hacker News, Wiby | none | 6 h | 3 |
| `anilist` | New anime entries | `graphql.anilist.co` | none | 60 min | 3 |
| `opml` | Import/export (not ingestion) | OPML file | n/a | n/a | 1 |

`*` Mastodon instances may disable anonymous public/hashtag previews. On
2026-12-07 `mastodon.social` answered `422` ("This method requires an
authenticated user") for `/api/v1/timelines/public`, while the hashtag and
trends endpoints still worked. The adapter maps that status to a clear
"use a hashtag feed or another instance" error rather than retrying.

## 1. Hacker News

**Why it is first.** Stable public API, no auth, high signal, trivial item
shape, and a good scheduler test.

### Endpoints

- Firebase: `https://hacker-news.firebaseio.com/v0/topstories.json`,
  `newstories.json`, `beststories.json`, `askstories.json`, `showstories.json`,
  `jobstories.json`, and `item/{id}.json`.
- Algolia: `https://hn.algolia.com/api/v1/search?tags=front_page`,
  `search_by_date`, `search?query=...&tags=story`. This is a public,
  unauthenticated search proxy with score/comment counts in one response.

### Mapping

- ID: the HN item id.
- Title: `title`; `text` fallback for Ask/Show/Jobs.
- URL: `url` or `https://news.ycombinator.com/item?id=<id>`.
- Author: `by`; published: `time` (Unix seconds).
- Score/comments: `score`/`descendants` from Firebase; Algolia gives
  `points`/`num_comments`.
- Tags: list name (`top`, `new`, `best`, `ask`, `show`, `jobs`), plus `hn`.

### Strategy

- Use Algolia for `front_page` and search: one request gives a full page with
  scores. Use Firebase for `top/new/best` and item hydration.
- Cap item lookups per run (for example 60) and cache item details. The
  `/v0/topstories.json` list can be 500 ids; do not fetch all of them every
  five minutes.
- Comments are not ingested in v1. Link to the HN thread; on-demand comments
  are a later feature.

### Caveats

- Firebase has no documented rate limit; do not exploit that. One list request
  per interval plus a bounded number of item requests is polite.
- Algolia is an independent service; its availability and ranking can differ
  from the HN front page. Prefer Firebase for canonical lists.
- Some items are deleted/dead; skip them.
- Polls/jobs have different shapes; skip or map carefully.

Docs: https://github.com/HackerNews/API, https://hn.algolia.com/api

**Verified 2026-12-07:** `topstories.json` returned ids; Algolia
`tags=front_page` returned hits with `points`, `num_comments`, and `url`.

## 2. Lobsters

### Endpoints

- JSON: `https://lobste.rs/hottest.json`, `https://lobste.rs/newest.json`,
  `https://lobste.rs/t/{tag}.json`.
- RSS: `https://lobste.rs/rss`, `https://lobste.rs/t/{tag}.rss`; multi-tag RSS
  is also supported by the site (`/t/programming,audio.rss`).
- Story JSON fields: `short_id`, `created_at`, `title`, `url`, `score`,
  `flags`, `comment_count`, `description`, `description_plain`,
  `submitter_user`, `user_is_author`, `tags`, `short_id_url`, `comments_url`.

### Mapping

- ID: `short_id`.
- URL: `url` or `short_id_url` for text posts.
- Author: `submitter_user`; published: `created_at`.
- Score/comments: `score`/`comment_count`.
- Tags: `tags` plus `lobsters`.
- Description: `description` (HTML) or `description_plain`.

### Caveats

- Tags are a small predefined set; filter by tag in the source config or in a
  channel.
- `flags` is not a quality signal for us; ignore it.
- The site is small and asks for polite use; one request per configured feed
  every 10 minutes is ample.
- RSS is the fallback if the JSON shape changes.

Docs: https://lobste.rs/about (API/RSS sections), https://lobste.rs/rss

**Verified 2026-12-07:** `hottest.json` and `t/programming.json` returned the
fields above.

## 3. RSS / Atom / JSON Feed

### What it covers

Blogs, newsletters, podcasts, project news, forums with feeds, GitHub release
feeds, YouTube channel feeds, and many sites that do not expose a JSON API.
This is the universal adapter and the most likely source of long-tail content.

### Endpoints

- Any user-supplied `http(s)` URL returning RSS 0.9x/1.0/2.0, Atom 1.0, or
  JSON Feed.
- `feed-rs` parses all of the above. The adapter should also accept a feed
  discovered from a website later (HTML `<link rel="alternate">`), but not in
  v1: the user pastes the feed URL.

### Mapping

- ID: feed entry id/guid; fall back to canonical link.
- Title, summary/content, authors, published/updated, categories/tags,
  enclosures (podcasts), language.
- Media: enclosure URLs and image links; no bytes stored.
- Podcasts: store `audio` enclosure metadata; playback is a later UI feature.

### Strategy

- Conditional GET with ETag/Last-Modified.
- Sanitize content with the allow-list; cap stored content at ~256 KB.
- Detect a feed by trying `feed-rs`; if it fails, report the content type and a
  short error, not the body.
- OPML import/export is part of this adapter's UI, not a source kind.

### Caveats

- Feed content varies wildly; never assume HTML is well-formed.
- Many feeds contain tracking parameters; canonicalization and dedupe handle
  the display, but the original URL is kept for opening.
- Some feeds are huge; cap entries per run (default 100) and content size.
- Podcasts use enclosures with large audio files; do not fetch the audio, only
  keep the URL.

Docs: https://www.rssboard.org/rss-specification,
https://datatracker.ietf.org/doc/html/rfc4287,
https://www.jsonfeed.org/version/1.1/

**Verified 2026-12-07:** a YouTube channel feed and a GitHub release Atom feed
both parsed as expected with standard feed tooling.

## 4. Bluesky (AT Protocol)

### Public read path

Use `https://public.api.bsky.app/xrpc/<method>` for public data. Most
`app.bsky.*` GETs work without auth. Authenticated requests belong on the
user's PDS, not the public AppView.

Useful methods:

- `app.bsky.feed.getFeed` — a custom feed by AT-URI, with a cursor.
- `app.bsky.feed.getAuthorFeed` — one actor's posts/replies/reposts.
- `app.bsky.feed.getPostThread` — on-demand thread loading.
- `app.bsky.actor.getProfile` — resolve a handle/DID for display.
- `app.bsky.feed.searchPosts` — **requires authentication** in practice; a
  logged-out call to the public AppView returned `403` on 2026-12-07. Do not
  offer anonymous search.

Known public feed presets should be configurable, not hard-coded assumptions.
The "What's Hot" feed URI used for verification was:

```text
at://did:plc:z72i7hdynmk6r22z27h6tvur/app.bsky.feed.generator/whats-hot
```

Store feed URIs as source config and let the user add any feed generator URI.
Validate that it starts with `at://` and contains `/app.bsky.feed.generator/`.

### Mapping

- ID: post `uri` (stable).
- URL: `https://bsky.app/profile/{handle}/post/{rkey}`.
- Author: `author.handle` / `displayName`, with `author.did` and avatar.
- Published: `record.createdAt`.
- Text: `record.text`; media/embed: images, external link card, video thumb.
- Engagement: `likeCount`, `repostCount`, `replyCount`, `quoteCount` when
  present.
- Tags: hashtags parsed from the text plus `bluesky:<feed-name>`.

### Caveats

- Public AppView is cached and per-IP rate-limited without a published exact
  budget; 10-minute intervals and a small page size are appropriate.
- `getFeed` and `getAuthorFeed` return a pagination cursor. The adapter stores
  it for the user-triggered "Older" action; scheduled polls always request the
  first page.
- Author feeds can include reposts and replies; expose filters
  (`posts_no_replies`, etc.) in the source form.
- Search, home timeline, notifications, and follow graphs need auth; defer.
- Some authors opt out of logged-out visibility; respect missing/blocked
  posts.
- Media URLs are CDN links; do not proxy them by default.

Docs: https://docs.bsky.app/docs/api/app-bsky-feed-get-feed,
https://docs.bsky.app/docs/api/app-bsky-feed-get-author-feed,
https://bsky.network/docs/bluesky-api/request-proxying/

**Verified 2026-12-07:** `getFeed` with the What's Hot URI returned posts
without auth; `searchPosts` returned `403`.

## 5. Mastodon

### Endpoints

- `GET /api/v1/timelines/public?local=true&limit=40` — public timeline.
- `GET /api/v1/timelines/tag/{hashtag}?limit=40` — hashtag timeline; supports
  `any[]`, `all[]`, `none[]`, `local`, `remote`.
- `GET /api/v1/trends/statuses?limit=20` — trending statuses.
- `GET /api/v1/accounts/lookup?acct={acct}` — resolve an author handle.
- `GET /api/v1/accounts/{id}/statuses?limit=40&exclude_replies=true&exclude_reblogs=true`
  — one author's public posts.
- `GET /api/v1/trends/tags`, `GET /api/v1/trends/links` — discovery.
- `GET /api/v1/instance` — capabilities, including
  `configuration.timelines_access` and `api_versions`.

Public and hashtag timelines are anonymous on many instances, but an instance
may require an app token or disable previews. The adapter must probe the
instance and surface a clear error.

### Mapping

- ID: status `id` (instance-local; combine with instance host for the external
  id).
- URL: `url` (canonical) or `uri`.
- Author: `account.display_name`/`acct`, profile URL, avatar.
- Published: `created_at`.
- Content: `content` (HTML), `spoiler_text` (content warning), `tags`,
  `media_attachments`, `poll`.
- Engagement: `favourites_count`, `reblogs_count`, `replies_count`.
- Language: `language`.

### Caveats

- Rate limit: 300 requests / 5 minutes per IP by default; honor
  `X-RateLimit-*` and `Retry-After`.
- Public timeline can be noisy; prefer hashtag or local feeds.
- Home timeline requires a user token; defer to an authenticated phase.
- Content warnings: store `spoiler_text` separately and hide the body behind a
  disclosure in the UI. The adapter does not inline the warning into the body.
- Backfill uses the oldest status id as `max_id`; a scheduled fetch stores it.
- Different server software (Glitch, Hometown, GoToSocial) may implement a
  subset; validate the endpoint and version rather than assuming Mastodon.

Docs: https://docs.joinmastodon.org/methods/timelines/,
https://docs.joinmastodon.org/api/rate-limits/,
https://docs.joinmastodon.org/entities/Instance/

**Verified 2026-12-07:** the tag and trends endpoints worked anonymously on
`mastodon.social`; the public timeline returned `422` and was mapped to an
actionable auth/instance error. Not every instance behaves the same way.

**Verified 2026-12-09:** `accounts/lookup` and an account's public statuses
worked anonymously on `mastodon.social` for `@louistrations`. The author mode
uses the account id from lookup and excludes replies and boosts.

## 6. Lemmy

### Endpoints

- `GET /api/v3/post/list?type_=All&sort=Hot&limit=20&page=1`
- `GET /api/v3/post/list?type_=All&sort=Hot&limit=20&community_name=technology`
- `GET /api/v3/community/list?sort=Hot&limit=20`
- `GET /api/v3/site` for instance metadata/version.
- `GET /api/v3/post?id={id}` and `GET /api/v3/comment/list?post_id={id}` for
  on-demand detail/comments.

Lemmy 1.0 introduced API v4 and keeps API v3 compatibility for existing apps.
Use v3 for broad reach; add a v4 capability path later if a feature requires
it. A `GET /api/v4/post/list` on lemmy.world returned `404` on 2026-12-07,
while v3 worked, which confirms v3 as the safe default.

### Mapping

- ID: `post.id` plus instance host (federated ids repeat across instances).
- URL: `post.url` (link) or the local post URL
  `https://{instance}/post/{id}`.
- Title: `post.name`; body: `post.body`.
- Author: `creator.name` / `creator.actor_id`.
- Community: `community.name` / `community.title`.
- Published: `post.published`.
- Score/comments: `counts.score` / `counts.comments`.
- Tags: community name, instance, `lemmy`; optional `post.tags`.
- Media: `post.thumbnail_url`, `post.url_content_type`.

### Caveats

- One source per community is the sane default. Instance-wide `type_=All` is
  noisy and can be huge; expose it as an advanced option only.
- A 404 from `/api/v3/post/list` is reported as an instance/API mismatch, not
  a generic HTTP failure. Backfill increments the `page` query parameter.
- Federated posts can be removed/deleted upstream; honor `removed`/`deleted`.
- Instance API versions and rate limits vary. Probe `/api/v3/site` and cache.
- `auth` is optional for public listings; do not send credentials in v1.
- NSFW flag: hide by default unless the user enables it.

Docs: https://join-lemmy.org/api/main,
https://join-lemmy.org/docs/contributors/04-api.html

**Verified 2026-12-07:** `https://lemmy.world/api/v3/post/list?type_=All&sort=Hot&limit=2`
returned public posts without auth; v4 was not available on that instance.

## 7. PieFed

PieFed is a federated link-aggregator with its own API under `/api/alpha/`,
not a drop-in Lemmy API. Keep it as a separate adapter even though the content
model is similar.

### Endpoints

- `GET /api/alpha/post/list?sort=Hot&type_=All&limit=20&page=1`
- `GET /api/alpha/post/list?community_name=technology&sort=Hot&limit=20`
- `GET /api/alpha/post/list?topic_id=...` / `feed_id=...` (PieFed-specific)
- `GET /api/alpha/community/list?sort=Hot&limit=20`
- `GET /api/alpha/site` / `/api/alpha/site/version` for instance metadata.
- `GET /api/alpha/comment/list?post_id=...` for on-demand comments.

The public `post/list` endpoint worked anonymously on `piefed.social` on
2026-12-07. The OpenAPI document is generated; use it for field names and
versioning.

### Mapping

- ID: `post.id` plus instance host.
- URL: `post.url` or the local post URL.
- Title: `post.title`; body: `post.body`.
- Author/community: `creator` / `community` view objects.
- Published: `post.published`.
- Score/comments: `counts.score` / `counts.comments`.
- Tags: community name, `post.tags`, `piefed`.

### Caveats

- The API is alpha and field names can change; pin a fixture and keep the
  adapter tolerant of missing optional fields.
- A 404 from `/api/alpha/post/list` is reported as an instance/API mismatch.
  Backfill increments the `page` query parameter.
- Some instances/topics may require auth for subscriptions; public lists are
  anonymous.
- Do not reuse the Lemmy config/validation just because the shape looks
  similar. Separate config and tests.

Docs: https://freamon.github.io/piefed-api/ (OpenAPI),
https://piefed.social/c/piefed_api

**Verified 2026-12-07:** `https://piefed.social/api/alpha/post/list?limit=2&sort=Hot&type_=All`
returned public posts without auth.

## 8. Steam News

### Endpoint

```text
GET https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/
    ?appid={appid}&count=20&maxlength=2000&format=json
```

Optional `feeds` filters by feed name; the response includes `feedname`,
`feedlabel`, `feed_type`, `date` (Unix seconds), `contents`, `url`, `gid`.
No API key is required for this endpoint.

Fallback RSS:
`https://store.steampowered.com/feeds/news/app/{appid}/?cc=US&l=english`.

### Mapping

- ID: `gid`.
- Title: `title`; body: `contents` (often plain text or light HTML).
- URL: `url`.
- Author: `author`; published: `date`.
- Tags: app id, `feedname`, `feedlabel`.
- Media: none in the API; the news page has images, but do not scrape.

### Caveats

- One source per app ID; the user adds the games they care about.
- Duplicate announcements can appear across feed types (community, updates,
  blog). Prefer `steam_community_announcements` and `steam_updates`, and dedupe
  by title+gid.
- The API has no language parameter; `l=` is ignored. External news outlets
  can therefore appear in several languages. The source's optional
  `language = "en"` setting detects each item with `whatlang` and stores only
  reliably English items, setting the item language to `en`. `language = "all"`
  remains the default. The public store RSS fallback already requests English.
- The API is stable but undocumented in places. The adapter falls back to the
  public store RSS feed when the Web API fails for a reason other than an
  explicit rate limit or invalid config.
- Respect Steam's terms; one request per app per 30 minutes is plenty.

Docs: https://steamcommunity.com/dev (Web API overview),
https://partner.steamgames.com/doc/webapi/ISteamNews

**Verified 2026-12-07:** `GetNewsForApp/v2` for appid 440 returned news items
without a key.

## 9. Civitai

### Endpoint

```text
GET https://civitai.com/api/v1/models
    ?limit=20
    &sort=Most%20Downloaded
    &period=Week
    &nsfw=false
```

Optional filters: `types` (comma-separated, for example `Checkpoint,LORA`),
`query`, `tag`, and a cursor returned in `metadata.nextCursor`. The same API is
available on `https://civitai.red`. The site API is public; an account token is
only needed for account-specific endpoints and is not used in v1.

### Mapping

- ID: model `id`.
- URL: `https://{site}/models/{id}?modelVersionId={latestVersion.id}`.
- Title: model `name`.
- Author: `creator.username`.
- Published: latest model version `publishedAt`.
- Body: model `description` (HTML; sanitize and truncate).
- Tags: model `tags`, `type`, latest version `baseModel`, `civitai`.
- Media: latest version `images`, limited to four. When `nsfw=false`, drop
  images with `nsfwLevel > 1`, `minor`, or `poi`. Never proxy the image bytes.
- Score: `downloadCount` (fallback `thumbsUpCount`); comments:
  `commentCount`.

### Strategy

- One source is a trending query: site, sort, period, optional type/query/tag,
  and an NSFW switch. Default `nsfw=false` and a weekly "Most Downloaded" view.
- Use a 60-minute interval. The public API is cached and rate-limited; do not
  poll every few minutes.
- The list is a top-N view. Do **not** persist `nextCursor` for scheduled polls:
  a new model above the cursor would be missed. Cursors are useful for a future
  manual "load more" action only.
- Treat `civitai.red` as a configured mirror, not an automatic fallback. The
  adapter validates the host against the two allowed sites so a source cannot
  become an arbitrary SSRF proxy.

### Caveats

- Model descriptions can be very long and contain HTML; sanitize and cap them.
- NSFW filtering applies to both the model query and the images. The source
  form defaults to off; a user who enables it should still keep remote images
  off unless they want the image host to see their IP.
- Model versions update; using the model id as the external id means a new
  version updates the item and may move it back to the top. That is expected
  for a "new models" feed.
- The site API is public but not a stability contract; keep the fields we read
  optional and tolerate additions.
- Steam/Civitai content can be large media; the reader only stores URLs and
  metadata, never the binary.

Docs: https://developer.civitai.com/site/,
https://developer.civitai.com/site/reference/models

**Verified 2026-12-07:** `GET /api/v1/models?limit=1&sort=Most%20Downloaded&period=Week&nsfw=false`
returned a model with a creator, tags, stats, model versions, and images. Both
`civitai.com` and `civitai.red` answered `200` for the public models endpoint.

## 10. arXiv

### Endpoint

```text
GET https://export.arxiv.org/api/query
    ?search_query=cat:cs.AI
    &sortBy=submittedDate&sortOrder=descending
    &start=0&max_results=50
```

The API returns Atom 1.0 with `arxiv:` extensions. Query prefixes: `ti`, `au`,
`abs`, `co`, `jr`, `cat`, `rn`, `all`; boolean `AND`/`OR`/`ANDNOT`; phrases in
quotes; `submittedDate:[YYYYMMDDTTTT+TO+YYYYMMDDTTTT]`.

### Mapping

- ID: arXiv id from the entry `<id>` (strip `http://arxiv.org/abs/`); include
  version if present.
- Title: `<title>`.
- Authors: `<author><name>`.
- Published/updated: `<published>` / `<updated>`.
- Summary: `<summary>` (abstract).
- Links: alternate abstract, related PDF, DOI.
- Categories: `<category term>` and `<arxiv:primary_category>`.
- Comment/journal ref: `<arxiv:comment>`, `<arxiv:journal_ref>`.

### Caveats

- The API asks for a **3-second delay** between calls and recommends no more
  than one call per day for the same query because results update on a daily
  submission cycle. The adapter schedules at 24h and enforces a one-hour
  per-source minimum, so a manual refresh cannot become a poll.
- `max_results` is capped at 30,000 in slices of 2,000; do not request huge
  pages.
- arXiv requests attribution: "Thank you to arXiv for use of its open access
  interoperability." Do not use arXiv branding as an endorsement.
- HF daily papers often link to the same arXiv papers. The HF adapter sets a
  dedupe hint to `https://arxiv.org/abs/{id}`, and the arXiv adapter strips
  version suffixes, so the same paper groups across both sources.

Docs: https://info.arxiv.org/help/api/index.html,
https://info.arxiv.org/help/api/user-manual.html,
https://info.arxiv.org/help/api/tou.html

**Verified 2026-12-07:** `cat:cs.AI` returned an Atom feed with entries,
authors, categories, and links.

## 11. Hugging Face

### Endpoints

- Models: `https://huggingface.co/api/models?sort=trendingScore&direction=-1&limit=50`
  (also `sort=likes`, `sort=downloads`, `search=...`, `filter=...`).
- Datasets: `https://huggingface.co/api/datasets?sort=trendingScore&direction=-1&limit=50`.
- Spaces: `https://huggingface.co/api/spaces?sort=trendingScore&direction=-1&limit=50`.
- Daily papers: `https://huggingface.co/api/daily_papers?limit=50`
  (supports `date` and `limit`; observed `page`/`offset` are ignored).
- Paper detail: `https://huggingface.co/api/papers/{arxiv_id}`.
- Blog RSS: `https://huggingface.co/blog/feed.xml` (use the RSS adapter).

Public endpoints; an optional token raises rate limits for heavy use. v1 does
not require one.

### Mapping

- Models/datasets/spaces: id (`modelId`/`id`), likes, downloads,
  trendingScore, tags, pipeline_tag, library_name, createdAt.
  URL: `https://huggingface.co/{models|datasets|spaces}/{id}`.
- Daily papers: paper id (arXiv id), title, authors, summary, upvotes,
  submitted by, GitHub/project links, published date.
  URL: `https://huggingface.co/papers/{id}`.
- Tags: pipeline tag, library, license, base model, `huggingface`, mode.

### Caveats

- The Hub API is public but rate-limited; 60-minute intervals and a page size
  of 50 are appropriate.
- The docs moved to an OpenAPI playground; pin the fields you use and tolerate
  additions.
- Trending scores are relative and change; store the raw score and timestamp.
- Daily papers are a curated subset; they are not a full arXiv replacement.
- Dedupe HF daily papers against arXiv by arXiv id. Implemented through the
  adapter's `dedupe_url` hint, which leaves the HF discussion link as the
  item's open target.
- Backfill steps backwards one calendar day at a time using `date`; the
  scheduled fetch records the latest daily batch date in the backfill cursor.

Docs: https://huggingface.co/docs/hub/en/api,
https://huggingface.co/docs/hub/en/api-endpoints (OpenAPI playground link)

**Verified 2026-12-07:** `api/models?sort=trendingScore` and
`api/daily_papers?limit=1` returned public data without auth.

## 12. YouTube channel RSS

### Endpoint

```text
GET https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}
```

The feed returns the 15 latest videos with `yt:videoId`, title, link, author,
published, `media:group` description, thumbnail, and statistics (where
available). It is public and does not use the Data API quota.

### Resolving a channel

The user can paste a channel URL (`https://www.youtube.com/@handle`,
`/channel/{id}`, `/c/{name}`, `/user/{name}`). Resolve on the first fetch and
cache the id in the source's `cursor_json`:

- `/channel/{id}` is already a channel id.
- `@handle` and `/c/` pages contain a `channelId` in the HTML. Fetch the page
  with the same safe client, extract `"channelId":"..."`, and store it.
- If resolution fails, ask for the `UC...` channel id.

Do not fetch the channel page on every poll; the cached id is reused until the
source config is edited (which clears the cursor).

### Mapping

- ID: `yt:videoId`.
- Title: `media:group/media:title` or entry title.
- URL: `https://www.youtube.com/watch?v={id}`.
- Author: feed author/name.
- Published: entry `published`.
- Summary: `media:description` (plain text), thumbnail URL.
- Tags: channel name, `youtube`.

### Optional Data API mode

When **Sources → Connections** contains a YouTube API key, YouTube sources
use it automatically:

- `GET https://www.googleapis.com/youtube/v3/playlistItems?part=snippet,contentDetails&playlistId=UU...&maxResults=50&key=...`
- The channel's uploads playlist is derived by replacing the `UC` prefix with
  `UU`.
- Each page returns up to 50 videos. `nextPageToken` is stored as the backfill
  cursor, so **Load more** / **Older** fetches the next page.
- Mapping uses the same `yt:video:{id}` external id as RSS, so adding a key
  upgrades existing items instead of duplicating them.
- The key is validated with a one-item `videos.list` request from the
  Connections test action.

The default YouTube Data API quota is 10,000 units/day; a playlist page costs
one unit. Key restrictions must allow server-side requests (IP restriction or
no application restriction).

### Caveats

- Channel RSS is an undocumented public feed. It is stable in practice but not
  covered by a contract; treat failures as expected and allow removal.
- Without a connection, only the latest 15 videos are available. **Load more**
  reports the connection requirement instead of implying older videos exist.
- Region/language can affect the page; the feed itself is usually neutral.
- The module retention window still applies to unsaved videos. Raise retention
  if you want a deeper YouTube archive; saved videos are never pruned.
- YouTube's terms may restrict automated access; keep it optional and
  user-enabled, and do not scrape watch pages.

Docs: no official feed docs; the feed format is widely documented. The
YouTube Data API v3 is the optional, quota-limited history path.

**Verified 2026-12-07:** the Fireship channel feed returned the expected Atom
+ Media RSS structure.

## 13. GitHub releases/tags/commits

### Endpoints

- Releases: `https://github.com/{owner}/{repo}/releases.atom`
- Tags: `https://github.com/{owner}/{repo}/tags.atom`
- Commits: `https://github.com/{owner}/{repo}/commits/{branch}.atom`

Public, no auth, Atom. For private repositories, the REST API with a token is a
separate authenticated feature (not v1).

### Mapping

- ID: Atom entry id (tag/commit SHA or release tag).
- Title: release/tag name or commit title.
- URL: entry link.
- Author: entry author.
- Published/updated: entry timestamps.
- Summary: release notes/commit message HTML (sanitize).
- Tags: repo, feed type, `github`.

### Caveats

- The Atom feed is limited to the most recent entries (often 10–20); no
  pagination. For full releases, the REST API (60 req/hour unauthenticated) is
  a fallback, but avoid it by default.
- Commits feeds can be noisy; default to releases/tags.
- Use conditional GET; GitHub sets ETag/Last-Modified.
- Private repos require auth and are deferred.

Docs: GitHub Atom feeds are documented in the GitHub changelog/help pages; the
REST API is https://docs.github.com/en/rest.

**Verified 2026-12-07:** `rust-lang/rust/releases.atom` returned a valid Atom
feed.

## 13.1 Wander decks

Wander is a sampler, not a subscription per site. One `wander` source selects
one or more decks and draws `samples` items from each on every refresh.

### Endpoints

- **blogs**: `https://indieblog.page/dailyfeed?num=N` — RSS of N random posts
  from the indieblog.page collection of personal blogs. The feed is regenerated
  daily; `weeklyfeed` is available for a slower cadence.
- **curiosities**: `https://{language}.wikipedia.org/api/rest_v1/page/random/summary`
  — one random Wikipedia article summary per request.
- **tech**: `https://hacker-news.firebaseio.com/v0/topstories.json` followed by
  `item/{id}.json` — a shuffled top-list sample with score and comment counts.
- **oldweb**: `https://wiby.me/json/?q={query}` — Wiby's public JSON search.
  The adapter rotates a local list of old-web queries and picks a random result.

### Mapping

- Blogs: the RSS mapping, retagged with `wander`, `wander-blogs`, and
  `indieblog`.
- Curiosities: article title, summary, canonical Wikipedia URL, thumbnail or
  original image, language, and `wikipedia`.
- Tech: HN story title, URL, author, time, score, comments, and `hn`.
- Old web: Wiby title, URL, snippet, and `wiby`.

Every item carries `wander` and `wander-<deck>` tags, so a channel can provide
per-deck views without separate sources. Deck errors are warnings when other
decks succeed; the source only fails if every selected deck fails.

### Caveats

- Random sampling is intentionally repeatable only within a refresh. Canonical
  URL dedupe prevents the same item from being stored twice.
- The blogs feed is daily, so a more frequent interval mostly rechecks the same
  random posts. Six hours is the default.
- Wikipedia language codes are validated; `en` is the default.
- Wiby search results can point at very old or plain-HTTP sites. The reader
  still applies the normal safe HTTP client and on-demand readability pass.
- No arbitrary HTML crawling. These are documented RSS/JSON endpoints.

**Verified 2026-12-09:** indieblog.page daily feed, Wikipedia random summary,
Hacker News Firebase items, and Wiby JSON search all returned valid responses.

## 13.2 AniList (new anime entries)

### Endpoint

`POST https://graphql.anilist.co` with a GraphQL query. Public data needs no
key. The adapter stores the highest seen AniList ID and polls:

```graphql
Page(page: 1, perPage: 50) {
  pageInfo { hasNextPage }
  media(type: ANIME, sort: ID_DESC, format_in: $formats, isAdult: $adult) {
    id idMal title { romaji english native } description
    format status season seasonYear startDate { year month day }
    episodes duration countryOfOrigin isAdult averageScore popularity
    coverImage { extraLarge large medium } siteUrl
    studios { nodes { name isAnimationStudio } }
    externalLinks { site url type }
  }
}
```

AniList has no `id_greater` argument. New entries are found by sorting
`ID_DESC` and keeping only IDs above the stored high-water mark. The scheduled
fetch pages forward until it sees a known ID.

### Backfill

The backfill cursor is a page number. Each **Load more** / **Older** fetch reads
the next `ID_DESC` page, returns entries below the high-water mark, and stores
`page + 1`. New entries inserted at the top can shift later pages, so overlap
is expected; AniList IDs deduplicate it. Backfilled items use the anime start
date for chronological display; scheduled new entries use fetch time so they
land at the top.

### Mapping

- ID: `anilist:{id}`; MAL URL: `https://myanimelist.net/anime/{idMal}` when
  present.
- Title: English, then romaji, then native.
- Content: sanitized AniList description, with a **MyAnimeList** link appended
  when `idMal` exists.
- Image: `coverImage.extraLarge` or `large`, with medium as preview.
- Author: first animation studio.
- Tags: `anime`, `anilist`, `anilist-{format}`, `anilist-{status}`.
- `dedupe_url`: the MAL URL when available, so a future MAL source groups
  instead of duplicating. Within AniList, IDs are unique.

### Caveats

- New AniList IDs include old catalog additions as well as upcoming shows. Use
  format/status filters if you only want upcoming releases.
- Some entries, especially Chinese ONAs and shorts, have no `idMal`.
- AniList is not an exact mirror of MyAnimeList; AniList IDs are the stable
  identity here.
- Rate limit is 90 requests/minute, currently often degraded to 30/minute. One
  request per refresh and one per Load more is far below that.

**Verified 2026-12-10:** the ID_DESC query, format/country filters, and an
AniList airing-schedule query all returned valid responses.

## 14. OPML (import/export)

Not an ingestion source. OPML 2.0 import adds one `rss` source per outline with
`xmlUrl`; export writes all `rss` sources. Preserve folder names as source
labels. Do not import remote OPML URLs in v1; the user uploads/pastes a file.

Docs: http://opml.org/spec2.opml

## 15. Considered but deferred

| Source | Why not v1 | Revisit |
| --- | --- | --- |
| Reddit | Official API requires an OAuth app and has free-tier limits; `.rss` is blocked/rate-limited for many clients | Optional OAuth adapter |
| X/Twitter | No free read API; paid tiers only | Not planned |
| Threads | Meta app review and auth; no anonymous public API | Not planned |
| Telegram channels | No official free channel-read API; scraping is fragile | Not planned |
| Nostr | No central API; relay set, event verification, and key management are a separate project | Possible later |
| Tildes | No documented public API; RSS is limited/uncertain | Check later |
| Dev.to | Free public API (`/api/articles?tag=...&top=...`), easy to add | Could be a quick adapter |
| Product Hunt | GraphQL API requires a developer token/OAuth; not anonymous | Authenticated phase |
| Podcasts | Already covered by RSS enclosures; playback UI is the missing piece | Phase 5 UI |
| Hacker News comments | Requires recursive item fetching and a comment tree | On-demand later |
| Lemmy/Mastodon comments | On-demand detail endpoints exist | On-demand later |

## 16. Verification log

Commands run on 2026-12-07 (public endpoints only):

```bash
curl -fsSL https://lobste.rs/hottest.json | head
curl -fsSL 'https://lemmy.world/api/v3/post/list?type_=All&sort=Hot&limit=2'
curl -fsSL 'https://piefed.social/api/alpha/post/list?limit=2&sort=Hot&type_=All'
curl -fsSL 'https://public.api.bsky.app/xrpc/app.bsky.feed.getFeed?feed=at://did:plc:z72i7hdynmk6r22z27h6tvur/app.bsky.feed.generator/whats-hot&limit=2'
curl -fsSL 'https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid=440&count=3&format=json'
curl -fsSL 'https://civitai.com/api/v1/models?limit=2&sort=Most%20Downloaded&period=Week&nsfw=false'
curl -fsSL 'https://civitai.red/api/v1/models?limit=1'
curl -fsSL 'https://export.arxiv.org/api/query?search_query=cat:cs.AI&sortBy=submittedDate&sortOrder=descending&max_results=1'
curl -fsSL 'https://huggingface.co/api/models?sort=trendingScore&direction=-1&limit=2'
curl -fsSL 'https://www.youtube.com/feeds/videos.xml?channel_id=UCsBjURrPoezykLs9EqgamOA'
curl -fsSL 'https://github.com/rust-lang/rust/releases.atom'
```

Results: all returned public data except `app.bsky.feed.searchPosts`, which
returned `403` without auth. This is why search is not part of the anonymous
Bluesky source.

## 17. Attribution and terms

Each adapter should link to its source's terms in the add-source form and in
`docs/SOURCES.md`. Minimum requirements:

- arXiv: acknowledge arXiv data usage and do not imply endorsement.
- Mastodon/Lemmy/PieFed: respect the instance's rules and rate limits.
- Bluesky: use the public AppView for public data; do not scrape private data.
- Steam: respect the Steam Web API terms.
- Hugging Face: respect the Hub API terms and rate limits.
- YouTube: channel RSS is undocumented; keep the adapter optional.
- RSS: respect the publisher's copyright; store excerpts, link to the original,
  and do not bypass paywalls.


## Custom JSON APIs

For public JSON endpoints without OAuth, use the declarative `json` source
kind described in [`CUSTOM_SOURCES.md`](CUSTOM_SOURCES.md).


## Image-board APIs

Public boards that serve images directly and allow normal API use:

- **Danbooru:** public `/posts.json`; use `rating:general` for a safe feed.
  Reads are globally limited to about 10 requests/second, so keep automation
  around one request/second or slower. Images are served from `cdn.donmai.us`.
- **Konachan.net:** public Moebooru `/post.json`; the `.net` host is the safe
  board. Images are served directly. Use `rating:safe`.
- **Sakugabooru:** public Moebooru `/post.json`; animation clips with preview
  images served directly. Use `rating:safe`.
- **Safebooru.org:** public Gelbooru-style DAPI; images are served directly.
  Use `rating:safe` or `rating:general`.

Gelbooru requires an API key/user ID and its image CDN deliberately blocks
non-Gelbooru referrers. Do not forge a `Referer` to bypass that protection;
use Gelbooru metadata/links only, or use one of the direct-image boards above.




### Adult sources

Feed does not ship catalog presets for adult image boards. They can be
configured as local JSON sources using the same public APIs; keep those
configurations local to the installation. Gelbooru remains unsupported because
its CDN blocks non-Gelbooru referrers.


## Twitch

Official API: `https://dev.twitch.tv/docs/api/`. Feed uses the app
client-credentials flow; no user login or redirect URL is needed.

- Token: `POST https://id.twitch.tv/oauth2/token` with `client_id`,
  `client_secret`, and `grant_type=client_credentials`. Tokens are cached in
  `provider_tokens` and refreshed before expiry.
- `GET /helix/users?login={channel}` resolves the channel id.
- `GET /helix/streams?user_login={channel}` returns the current live stream.
- `GET /helix/videos?user_id={id}&type=archive` and `type=highlight` return
  VODs and highlights.
- Rate limits are point-based (800 points/minute for the app by default);
  Feed uses one refresh per 30 minutes per source and the shared per-host
  scheduler.
- Credentials are local plaintext in `feed.db`. Do not share backups or config
  exports containing them.
- Twitch content can contain mature streams; use source labels/channels and
  per-item hide/save controls. Feed does not bypass Twitch's player or embed
  restrictions.
