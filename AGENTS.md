# AGENTS

## What this is

An Orqella module. `module.toml` is the contract, `ui/` is the static page
bundle served in the module iframe, and `backend/` is a Rust sidecar. The UI is
plain HTML/CSS/JS with no build step. Runtime data lives in `data/` and is
ignored by git.

Read `docs/DESIGN.md`, `docs/CUSTOM_SOURCES.md`, and
`docs/IMPLEMENTATION_PLAN.md` before changing behavior. The design docs are
part of the deliverable, not stale commentary.

## Non-negotiables

- The sidecar binds `127.0.0.1:$ORQELLA_MODULE_PORT` and requires
  `X-Orqella-Module-Token` on every request, including `/health`.
- Never log the token, authorization headers, or full upstream response
  bodies. Never put credentials in `module.toml`, git, or the UI.
- The sidecar runs with `cwd` = module root. Keep mutable state under `data/`.
  Do not read or write arbitrary host paths.
- Every outbound URL goes through the safe HTTP client
  (`backend/src/http_client.rs`): http/https only, no userinfo, private/
  loopback/link-local address rejection, redirect re-checks, timeouts, and a
  response-size cap. Do not call `reqwest::get` directly from a pipeline step.
- Sanitize untrusted HTML with the allow-list in `backend/src/normalize.rs`
  before returning it to the page. The UI must never inject raw upstream HTML.
- Use SQLx runtime queries and numbered migrations. Do not use compile-time
  `query!` macros that need a live database. Migrations are forward-only.
- Keep the module anonymous-first. Do not add auth-required sources without a
  documented secret-storage design and a user-facing warning.
- Pipeline steps must respect declared rate limits and `Retry-After`, send a
  descriptive User-Agent, and use conditional requests where supported.
- Do not commit `backend/bin/`, `backend/target/`, `data/`, models, caches, or
  logs.

## Build and validate

```bash
./scripts/build-backend.sh
orqella module check .
cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml
```

Install locally with `orqella module dev .`. The `backend` permission is
sensitive; approve it in Settings → Modules before expecting the page to reach
the sidecar.

## Backend layout

- `src/main.rs` — environment, logging, pool, migrations, server lifecycle.
- `src/config.rs` — environment and module config parsing.
- `src/db.rs` — pool options, migrations, status queries.
- `src/http.rs` — router, token middleware, handlers, error shape.
- `src/pipeline/editor.rs` — the editor schema returned to the UI; completeness
  tests keep it aligned with the serde pipeline structs.
- `src/pipeline/templates.rs` — built-in example pipelines and their starting
  params. Templates build a pipeline; they are not a second source engine.
- `src/adapters/` — the pipeline adapter and shared contract. There is no
  per-site adapter or connector registry.
- `src/ingest.rs` — scheduler, due-source polling, concurrency, backoff, upsert.
- `src/repo.rs` — source/item/state queries, cursor pagination, pruning.
- `src/normalize.rs` — HTML allow-list, plain text, canonical URLs, dedupe keys.
- `src/http_client.rs` — the only outbound HTTP client.
- `src/opml.rs` — OPML import/export.
- `src/rank.rs` — features, deterministic score, diversity/exploration, learned model.
- `src/eval.rs` — offline replay metrics and the `eval` subcommand.

When adding a pipeline step or editable field, update `pipeline/editor.rs`,
`pipeline/schema.rs`, the editor completeness test, and the UI control that
renders the new field kind. When adding an example template, add it to
`pipeline/templates.rs`, include a default-params example, and add a recorded
or live smoke test. Do not add per-site adapters or hidden connector code.

## UI rules

- Load `/assets/theme.css`, `/assets/module.css`, then `app.css`.
- Use theme tokens and the shipped primitives. Do not hard-code a palette.
- Respect `context.theme` / `context.theme_id` for non-CSS decisions.
- Use `window.orqella.call("backend.request", ...)`; do not invent a bridge or
  try to read the shell cookie.
- Handle loading, empty, error, offline/sidecar-stopped, and narrow-screen
  states. The page must remain useful when the sidecar is not running.
- Do not add an external JS dependency or a dev server without a deliberate
  decision recorded in the design.

## Documentation

Update the docs when a contract changes: endpoint, table, pipeline field, ranking
signal, permission, packaging step, or retention rule. Keep `module.toml`,
`README.md`, and `docs/IMPLEMENTATION_PLAN.md` consistent with the code.
