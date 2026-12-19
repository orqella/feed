# Feed — implementation plan

This plan turns [`DESIGN.md`](DESIGN.md) into milestones. Estimates are
engineer-days for one person who knows the codebase; they are ranges, not
commitments. The ordering is deliberate: make ingestion and reading reliable
before adding recommendation complexity.

## Current status

M1, M2, M3, and M4 are implemented in this repository:

- [x] Module manifest, id `feed`, `node_scope = "hub"`, Rust sidecar.
- [x] README, AGENTS, design, source setup guide, implementation plan.
- [x] Rust crate with axum, SQLx/SQLite, migrations, token auth.
- [x] `/health`, `/api/v1/meta`, `/api/v1/status`.
- [x] Safe HTTP client, SSRF guard, rate limiter, scheduler, retention task.
- [x] Link, RSS/Atom/JSON Feed, and gallery adapters.
- [x] Bluesky, Mastodon, Lemmy, and PieFed adapters.
- [x] arXiv, Hugging Face, Steam, YouTube, and GitHub adapters.
- [x] Per-source cursor storage for resolved values such as YouTube channel ids.
- [x] Normalization, canonical URLs, cross-source dedupe, FTS search.
- [x] Items/sources/state/interactions/impressions/OPML API.
- [x] Reader UI, source management, health panel, keyboard actions, overview card.
- [x] Recommendation interaction log (the ranker itself is Phase 4).
- [x] Channel CRUD, filters, preview counts, rail, and 30s count cache (M4 step 1).
- [x] First page and overview independent of library counts; indexed recent
  items and embedding lookup, with channel totals filled in after navigation.
- [x] M2/M3 polish: backfill, content warnings, presets, error classification,
  Steam RSS fallback.
- [x] Deterministic ranking v1: 5k candidates, freshness/engagement/affinity,
  semantic similarity, diversity, exploration, and **Related** items.
- [x] Online learning: local logistic weights, decay, reset, status, and replay.
- [x] Build/check scripts, CI skeleton, and local smoke tests.
- [ ] Lobsters RSS fallback (JSON works; add only if the JSON shape changes).
- [ ] A deterministic mocked scheduler-run test (live smoke tests pass).
- [ ] Recommendation engine (Phase 4).

The repo is intentionally design-first: the contracts and failure modes are
written down before the adapters multiply. Live smoke tests cover one source
per template; pipeline mapping and validation are covered offline.

> **Later architecture:** the per-site adapters and recipe catalog described
> below were replaced by one declarative pipeline engine in the
> `pipeline-connector` work. See [`PIPELINE_PLAN.md`](PIPELINE_PLAN.md) and
> [`PIPELINE_EDITOR_PLAN.md`](PIPELINE_EDITOR_PLAN.md). The historical
> milestones remain for context; current source behavior lives in
> `backend/src/pipeline/`.

## Milestone map

| Milestone | Outcome | Estimate |
| --- | --- | --- |
| M0 — Scaffold | Installable module, Rust sidecar, SQLite, status UI | 1–2 d (mostly done) |
| M1 — Useful reader | Link feeds + RSS + gallery, list/reader, source management | 6–10 d |
| M2 — Social/federated | Bluesky, Mastodon, Lemmy, PieFed | 6–10 d |
| M3 — Research/gaming | arXiv, HF, Steam, YouTube, GitHub | 4–7 d |
| M4 — Personalization | Channels, For You, feedback, explanations, eval | 10–15 d |
| M5 — Release | Packaging, artifacts, polish, docs, index | 5–10 d |

Total: roughly 32–54 engineer-days. A usable private reader is M1; the
recommendation differentiator lands in M4. Do not start M4 before M1 is stable.

## M0 — Scaffold (1–2 d)

### Deliverables

- [x] `module.toml` with `entry`, `overview`, `node_scope = "hub"`,
  `permissions = ["backend", "storage"]`, config fields.
- [x] `backend/` Cargo project: axum, tokio, SQLx SQLite (bundled), chrono,
  tracing, serde.
- [x] Environment parsing:
  `ORQELLA_MODULE_PORT`, `ORQELLA_MODULE_TOKEN`, `ORQELLA_MODULE_CONFIG`,
  `FEED_DATA_DIR`, `HOME`.
- [x] SQLite pool with WAL/foreign keys/busy timeout; embedded migrations.
- [x] Token middleware with constant-time comparison; loopback bind.
- [x] `/health`, `/api/v1/meta`, `/api/v1/status`.
- [x] UI page and overview card with loading/empty/error/offline states.
- [x] `scripts/build-backend.sh`, `scripts/check.sh`, CI workflow.
- [x] `.gitignore` excludes `data/`, `backend/target/`, `backend/bin/`.

### Acceptance

```bash
./scripts/build-backend.sh
orqella module check .
cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml
```

- Sidecar starts with a test token, serves `/health`, creates `data/feed.db`,
  runs migrations, and returns counts.
- Requests without the token get `401`.
- `/health` returns 503 if the DB cannot be opened.
- The page shows a useful "sidecar not running" card when `backend` is not
  granted or the sidecar is stopped.
- `orqella module check .` passes.

### Notes

- Verify FTS5 is present in the bundled SQLite build with a smoke test. If a
  target lacks it, record the fallback in `/api/v1/status`.
- The default bwrap profile does not bind `/run/systemd/resolve`, so DNS
  resolution fails inside the sandbox on systemd-resolved hosts. M1 sets
  `sandbox = false` and documents the tradeoff; the sidecar only reads its
  module directory and network. Revisit when the daemon exposes a
  resolver-friendly profile.

## M1 — Useful reader (6–10 d)

This is the first version worth using daily.

### Backend

- [x] `SafeClient` (timeouts, size caps, redirect re-checks, private-address
  rejection, user-agent, `Retry-After`).
- [x] `Adapter` trait, registry, typed config validation, catalog metadata.
- [x] `hackernews` adapter:
  - lists: top/new/best/ask/show/jobs;
  - Algolia search path;
  - bounded item hydration and deleted/dead handling.
- [x] `lobsters` adapter: hottest/newest/tag; JSON primary. RSS fallback is a
  small follow-up.
- [x] `rss` adapter: RSS/Atom/JSON Feed via feed-rs; conditional GET; OPML
  import/export.
- [x] Gallery adapter: site/sort/period/type/query/tag, safe media filtering,
  and primary/mirror sites.
- [x] Scheduler: due-source polling, per-host limiter, concurrency cap, jitter,
  exponential backoff, manual refresh lane.
- [x] Normalization, canonical URL, dedupe key, cross-source grouping, FTS
  write, item upsert.
- [x] Retention task + `PRAGMA optimize` + WAL checkpoint.
- [x] API: items list/detail/state/interactions/impressions; sources CRUD,
  test, refresh; status; meta; OPML.
- [x] Error envelope and request body limit.
- [x] Fixture tests for each adapter; integration tests for source CRUD,
  pagination, read/save/hide, dedupe, state, and impressions. A mocked
  scheduler-run test is a follow-up.

### UI

- [x] App shell: channel rail, item list, reader pane (desktop); single column
  with reader sheet (mobile).
- [x] Add/edit source modal driven by `/api/v1/meta`.
- [x] Source health panel: last success/error, next fetch, item count, refresh.
- [x] List states: loading, empty, no sources, source error, sidecar offline.
- [x] Read/save/hide actions with optimistic UI; unread counts.
- [x] Keyboard: j/k, o/Enter, s, m, h, r, /, Esc.
- [x] Overview card: top 3 unread For You/All items + counts, setup link.
- [x] Theme tokens, narrow-screen pass.
- [x] Markdown/HTML body rendering and clean list snippets.
- [x] Resizable reader pane persisted in module storage.
- [x] Optional list thumbnails controlled by module settings.
- [x] Scrollable source manager and source form.

### Acceptance

- Add HN top, Lobsters hottest, and three RSS feeds in under two minutes.
- A manual refresh returns new items; a scheduled refresh runs unattended.
- 500+ items load in under 2 seconds; no duplicate `(source, external_id)`
  rows; restart preserves state. **Live smoke test: 23 sources, 1.4k+ items,
  zero source errors after a concurrent refresh burst; channel filters and
  backfill were smoke-tested on a temporary store.**
- Read/save/hide survive restart; unread counts update.
- A failing source does not block other sources; its error is visible.
- `cargo test`, clippy, fmt, and `orqella module check .` pass. **96 tests pass
  as of the 0.8.0 media/source pass.**
- Idle memory < 80 MB with ~5k items.

### Not in M1

- Bluesky/Mastodon/Lemmy/PieFed, arXiv/HF/Steam/YouTube/GitHub.
- The learned For You ranker; M1 records the interactions it needs.
- Recommendations beyond a simple chronological/engagement sort.
- Article extraction, comments, embeddings, MCP.

## M2 — Social and federated (6–10 d)

### Backend

- [x] `bluesky`: custom feed URI + author feed; filters; first page per run;
  no anonymous search (not offered).
- [x] `mastodon`: public/tag/trends; spoiler text; media; actionable error for
  instances that disable anonymous timelines.
- [x] `lemmy`: v3 community/instance listings; removed/deleted handling;
  optional sensitive-media flag.
- [x] `piefed`: alpha post/list; community/topic/feed; separate config and
  tolerant parsing.
- [x] Per-host limiters for instances; auth error classification
  (no fast retry).
- [x] Source test endpoint returns a sample item and warnings for each kind.
- [x] Mapping/validation tests for all four.
- [x] Capability-aware instance errors (404/422) and classified
  `last_error_kind` / `needs_attention` in source views.
- [x] Recorded minimal-payload tests for tolerant parsing.
- [x] Manual backfill cursors for older pages (scheduled polls still fetch the
  first page so new items are not missed).

### UI

- [x] Kind-specific field forms for instance/community/hashtag/feed URI.
- [x] Source labels for channels (e.g., `fediverse`, `ai`).
- [x] Source rows expose `last_error` and the edit flow.
- [x] A distinct "needs attention" badge for auth/instance errors.
- [x] Collapsible spoiler/content-warning disclosure.

### Acceptance

- Add one source of each kind and fetch at least one page.
- 429/`Retry-After` is honored; logs show the wait, not a retry storm.
- A disabled public timeline or auth-required instance produces a clear,
  actionable error; no credential prompt in v1.
- No source-specific token or header appears in logs.
- All fixtures pass offline; live smoke test is manual and optional.

## M3 — Research and gaming (4–7 d)

### Backend

- [x] `arxiv`: query builder, Atom parsing, 24h schedule, and a one-hour
  minimum between manual runs (stricter than the 3-second API courtesy).
- [x] `huggingface`: models/datasets/spaces trending + daily papers; mode
  select; page size.
- [x] `steam`: app ID, feed filters, `contents` normalization.
- [x] `youtube`: handle/URL to channel id resolution cached in `cursor_json`,
  channel RSS, and graceful failure.
- [x] `github`: releases/tags/commits Atom, conditional GET, public repos only.
- [x] Cross-source dedupe hints: arXiv id (version-insensitive) groups arXiv
  and Hugging Face daily-paper items by canonical URL.
- [x] Mapping/validation tests for all five.
- [x] Steam RSS fallback when the Web API fails.
- [x] Minimal-payload/field-moved parsing tests for the new adapters.

### UI

- [x] Kind-specific fields, placeholders, and validation for arXiv categories,
  HF modes, Steam app IDs, YouTube channels, and GitHub repos.
- [x] One-click add-source presets for arXiv, HF, Steam, YouTube, and GitHub.
- [x] Channel labels for "Research" and "Gaming" views can be created by hand.

### Acceptance

- arXiv makes at most one request per source per run and is scheduled daily;
  manual refreshes are spaced by the adapter's one-hour minimum.
- HF models/datasets/spaces/papers each return items; daily papers dedupe
  against arXiv by id.
- Steam app 440 returns news; YouTube Fireship-style channel resolves and
  returns 15 videos; GitHub releases Atom returns entries.
- Failures are isolated per source and visible in the health panel.

## M4 — Personalization (10–15 d)

### Channels

- [x] Channel CRUD, reorder, source membership, labels, include/exclude tags
  and keywords, authors/domains/languages, media, max age, sort.
- [x] Live preview count in the editor.
- [x] Built-in All/For You/Saved; user channels in the rail.
- [x] Channel-filtered unread counts, cached for 30s.

### Ranking v1

- [x] Candidate query with hard filters and a 5k cap.
- [x] Deterministic features: freshness, engagement, channel match, seen/read
  penalties, source/kind/tag/author/domain affinity, and semantic similarity.
- [x] Hand-tuned score with unit tests and normalization.
- [x] Diversity caps (2/source, 2/author, 3/domain, 4/cluster per 20) with
  relaxation.
- [x] Exploration slot (1 in 20), preferring an unrepresented semantic cluster.
- [x] `related` endpoint and semantic **Related** list.
- [x] Save/hide/more/less/open-original interactions update state immediately.

### Online learning

- [x] `interest_weights` load/update, bias, blend with prior, clamp.
- [x] Feature extraction from item/source metadata.
- [x] Pointwise update on explicit actions and long dwell; hides are ignored.
- [x] Pairwise RankNet-style update when an explicit opposite item exists.
- [x] 180-day lazy half-life; reset endpoint and UI.
- [x] "Based on N interactions" indicator.
- [x] Offline replay harness (`feed-server eval`) comparing chronological,
  engagement, and learned ranking (nDCG@20, precision@10, recall@50, AUC,
  diversity, coverage).
- [x] A deterministic seed for replay tests.

### Local semantic embeddings

- [x] `model2vec-rs` static model pinned and checksum-verified under
  `data/models/`.
- [x] Embed title/body/tags; store normalized f32 vectors and semantic clusters.
- [x] Cosine similarity as a ranking feature; related items via nearest
  neighbours.
- [x] Optional config toggle, semantic indexing status, and graceful fallback
  when the model is unavailable.

### Acceptance

- For You uses the blended local model; All stays chronological.
- The reader shows semantically related items; the model and semantic index
  status are visible under Sources.
- Save/more/open-original/less/unsave and long dwell update the model; hides
  do not. Reset restores the hand-tuned behavior.
- Top 20 is diversified when enough distinct sources exist; exploration is
  labeled.
- Ranking v1 is sub-millisecond warm and ~70–120 ms cold at 50k items for 5k
  candidates; the replay harness reports chronological/engagement/learned
  metrics.
- Unit tests cover features, penalties, affinity, diversity, exploration, and
  learned updates.

## M5 — Release and polish (5–10 d)

### Packaging

- [x] Release profile (`lto = "thin"`, `codegen-units = 1`, `strip = true`).
- [x] Build matrix workflow: linux-x86_64, linux-aarch64, macos-x86_64,
  macos-aarch64, windows-x86_64.
- [x] GitHub Actions: fmt, clippy, test, build, upload artifacts, SHA-256.
- [ ] Publish and add `[[backend.artifacts]]` URLs/checksums for every platform.
- [ ] `orqella module sign`; trust instructions; hosted module index entry.
- [ ] Clean-machine install from a signed artifact (needs hosted artifacts).

### Product polish

- [x] Reader mode (opt-in) with the safe client, size cap, readability
  extraction, and a clear privacy note.
- [ ] On-demand comments for HN/Lemmy/Mastodon (read-only) — deferred.
- [x] OPML import/export UI; JSON export/import.
- [x] Backup/restore doc and `VACUUM INTO` export (20 newest backups kept).
- [x] Retention visibility and prune-now UI (the interval itself stays in
  module settings).
- [x] Accessibility pass: focus, modal tab trap, labels, reduced motion, skip
  link, screen-reader basics.
- [x] Mobile pass at 360–430 px: reader sheet, full-screen modals, larger
  action targets.
- [x] Error copy pass; no raw upstream HTML or token in errors.
- [x] Performance check at 50k items: ranked For You cold ~70–120 ms (after
  channel counts), warm <1 ms; All list cold ~140–180 ms. Rank/count caches
  invalidate on item/source/state changes.

### Documentation

- [x] Update README with a 5-minute first-run guide (screenshots deferred).
- [x] Refresh `docs/CUSTOM_SOURCES.md` source setup and research guidance.
- [x] Add an About/privacy panel in the UI.
- [x] Add `CHANGELOG.md`.
- [x] Record final decisions in `DESIGN.md` (hub scope, embeddings, auth,
  retention).

### Acceptance

- Fresh Linux install works from the signed artifact with no toolchain
  (release workflow, package script, ML-DSA-65 signing, and docs are ready; publishing
  the five hosted artifacts is the remaining external step).
- macOS and Windows artifacts have CI build coverage; manual startup and any
  code-signing caveats still need a release run.
- Backup integrity and restore were verified on the live store (SQLite
  `integrity_check`, 21 sources, read/saved state preserved).
- Upgrade from the earlier v0.2.x/v0.3.x store has already run through schema 4
  and preserved sources/items/state; keep the pre-migration copy ritual.
- `orqella module check .`, clippy, fmt, and tests pass.
- No telemetry, no unconfigured network calls, no secrets in logs.

## Suggested two-week sequence

If the goal is a usable private reader quickly:

1. **Day 1:** Finish M0; verify FTS5, token auth, sandbox start.
2. **Days 2–4:** `SafeClient`, adapter trait, HN + Lobsters + RSS, database
   upsert, scheduler.
3. **Days 5–7:** Items/sources API, list/reader UI, add-source form, health
   panel.
4. **Days 8–9:** Retention, error states, keyboard, mobile, tests.
5. **Day 10:** Install, use it for a day, fix the top three annoyances.
6. Then decide whether M2 or M3 is more valuable before M4. Do not start the
   ranker with fewer than a few hundred interactions.

## Test strategy

### Unit

- Adapter parsing from fixtures (JSON, Atom, RSS, JSON Feed).
- Canonical URL and dedupe rules (utm, fragments, http→https, case).
- HTML sanitization (script, event handler, javascript/data URLs, iframes).
- SSRF guard (private, loopback, link-local, IPv6, redirects, userinfo).
- Scheduler backoff/jitter and rate-limit arithmetic.
- Ranker: feature extraction, normalization, blending, clamping, diversity,
  exploration bounds, reset.

### Integration

- SQLx migrations on an empty and previous-schema DB.
- Axum `oneshot` requests: auth, CRUD, pagination, errors, body limits.
- `wiremock` upstream: conditional GET, 304, 429 + Retry-After, 5xx, malformed
  payloads.
- A scheduler run against two mocked sources with different intervals and a
  shared host.
- Retention/prune with saved items and FTS cleanup.

### Manual

- Add each source kind against a live instance, then disable it.
- Leave the module running for 48 hours; check for leaks, duplicate items,
  rate-limit errors, and DB growth.
- Phone at 390 px; desktop at 1440 px; both built-in light and dark themes.
- On a large library, delay status and channel totals, then switch channels
  before they finish. Check first story paint and that the selection sticks.
- Stop the sidecar and confirm the page/overview degrade gracefully.
- Restore a backup on a clean install.

### CI

- Linux: fmt, clippy `-D warnings`, tests, `orqella module check` if the CLI is
  available.
- Build artifacts on tags/`workflow_dispatch`, not every push, to conserve
  Actions minutes (matching the org's current CI policy).
- No live API calls in CI. A separate manual smoke workflow can hit public
  endpoints and report differences.

## Risks and mitigations

| Risk | Likelihood | Impact | Mitigation |
| --- | --- | --- | --- |
| Source API drift | Medium | Broken adapter | Fixtures, tolerant parsing, per-source health, quick releases |
| Rate limiting/blocking | Medium | Missing items | Conservative intervals, per-host limiter, Retry-After, user-agent |
| SSRF/HTML XSS | Low but severe | Local compromise | Single safe client, allow-list sanitizer, tests, no raw HTML |
| SQLite WAL on network drives | Low | Corruption | Data stays in the local module dir; document no network shares |
| FTS5 unavailable on a target | Low | Search degraded | Build smoke test, LIKE fallback, status warning |
| Recommendation cold start | High | "For You" feels random | Blend with priors, exploration, channels, easy reset |
| Filter bubble | Medium | Narrow reading | Diversity caps, exploration, source/tag mute controls |
| Model download size (optional) | Medium | First-run friction | Off by default, separate feature, visible size |
| macOS/Windows signing | Medium | Install friction | Sign/notarize in release; document Gatekeeper/SmartScreen |
| Module binary size | Low | Install size | Strip/LTO; optional musl; measure each release |
| Auth scope creep | Medium | Secrets risk | Anonymous-first; dedicated secret design before adding auth |
| Legal/ToS changes | Low | Source removal | Per-source terms links; removable adapters; no scraping |
| Backup inconsistency | Medium | Data loss | `VACUUM INTO`, checkpoint, stop-sidecar guidance |

## Definition of done for v1.0

- A new user can install, add three sources, read, save, and hide items
  without reading documentation.
- Unattended ingestion runs for a week with no duplicate items and visible
  source health.
- For You is explainable, resettable, diverse, and measurably better than
  chronological on the user's own replay set.
- All data is in one portable SQLite file; export/import and backup/restore
  work.
- No runtime dependencies beyond the Orqella daemon and the signed binary.
- `orqella module check .`, fmt, clippy, tests, and a clean-machine install
  pass.
- The docs match the code; the source catalog is current.


## 0.8.0 follow-ups

- [x] SSRF-safe image proxy with bounded SQLite media cache.
- [x] Sensitive-media and content-warning thumbnail blur.
- [x] Today channel, hidden-items manager, hidden custom channels, nested
  source folders, per-host request spacing, and a quiet read-state model.
- [x] Declarative custom JSON API source kind and mapping docs.
- [x] Separate dev-database script; live data untouched by smoke tests.
