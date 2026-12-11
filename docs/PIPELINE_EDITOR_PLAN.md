# Phase 11 — Guided Pipeline Editor

Status: implemented in the `pipeline-connector` branch

Parent plan: [`PIPELINE_PLAN.md`](PIPELINE_PLAN.md)

## 1. Goal

Replace the current source dialog with one advanced editor that can represent
every valid pipeline configuration without per-site forms and without making raw
JSON the primary interface.

The pipeline document remains the source of truth. Templates become **examples**
that prefill the editor. There is no connector picker, no template-specific
source form, and no custom UI per source family.

The editor must be:

- complete: every schema field is reachable and editable;
- guided: the common path is forms, pickers, lists, and structured trees;
- explicit: advanced or opaque values are still editable without becoming a
  text-only JSON form;
- safe: no arbitrary code, no secret values, and no unredacted trace data;
- resilient: validation is inline, drafts survive navigation, and examples can
  be replaced without losing work without confirmation.

## 2. Non-goals

- A visual programming language or node graph.
- Expressions, loops, scripting, or arbitrary transforms.
- Editing source templates or adding per-site source UIs.
- A generic database or response-shape designer.
- Replacing the pipeline runtime or schema.
- Releasing or updating the module index.

## 3. UX model

Use a dedicated full-height editor surface, not the current modal. The modal is
too small for nested steps, mappings, trace output, and mobile use.

Desktop layout:

```text
┌──────────────────────────────────────────────────────────────────────┐
│ New source · [Examples ▾]                    [Validate] [Trace] [Save]│
├──────────────┬──────────────────────────────────────────┬────────────┤
│ Outline      │ Inspector                                │ Health     │
│              │                                          │            │
│ Basics       │ Selected step / mapping / pagination...  │ Errors     │
│ Steps        │                                          │ Warnings   │
│  · ids       │                                          │ Trace      │
│  · stories   │                                          │            │
│  · filtered  │                                          │            │
│  · items     │                                          │            │
│ Pagination   │                                          │            │
│ Backfill     │                                          │            │
│ Limits       │                                          │            │
│ Output       │                                          │            │
└──────────────┴──────────────────────────────────────────┴────────────┘
```

Narrow screens collapse to one pane with back navigation between outline,
inspector, and health.

Header controls:

- **Examples** dropdown grouped by family. Selecting an example previews its
  name, labels, content mode, and pipeline summary. Applying it replaces the
  draft only after confirmation when the draft is dirty.
- **Validate** always available.
- **Trace** runs up to three items with the current draft.
- **Save** disabled while there are blocking validation errors.
- **More** contains duplicate, import JSON, export JSON, and delete (edit mode).

The old Connector selector, presets row, template-only fields, and Examples
chips are removed. All sources use the same editor.

## 4. Data model boundaries

The editor edits one `pipeline` document plus source metadata:

```json
{
  "pipeline": { "version": 1, "steps": [], "pagination": {}, "backfill": {}, "limits": {}, "output": {} },
  "template": "example-id-or-null",
  "params": {},
  "credential_id": null
}
```

- `pipeline` is authoritative.
- `template` is retained only to label which example a source started from.
- `params` is retained for compatibility and migration; new custom edits do not
  depend on it.
- Editing any step, mapping, pagination field, or limit marks the source as
  custom. The editor no longer rebuilds the pipeline from template fields.

## 5. Schema-driven editor contract

Do not hard-code the pipeline schema in JavaScript. Add a backend endpoint:

`GET /api/v1/pipeline/editor-schema`

The response describes every editable surface:

```json
{
  "version": 1,
  "variables": [
    { "path": "config.params", "label": "Template parameters" },
    { "path": "config.credential_id", "label": "Credential id" },
    { "path": "cursor", "label": "Scheduled cursor" },
    { "path": "backfill", "label": "Backfill cursor" },
    { "path": "steps.<id>", "label": "Earlier step output" },
    { "path": "page", "label": "Current page" },
    { "path": "limit", "label": "Item limit" },
    { "path": "now", "label": "Fetch time" },
    { "path": "today", "label": "Fetch date" },
    { "path": "item", "label": "Current expanded item" }
  ],
  "field_kinds": ["text", "textarea", "number", "boolean", "select", "list",
    "string_list", "path", "template", "regex", "date", "json_tree",
    "key_value", "step_reference", "step_reference_list", "condition_list",
    "mapping", "media_filter", "language_detect", "auth", "branch_list"],
  "steps": {
    "http": { "label": "HTTP request", "fields": [] },
    "feed": { "label": "Feed read", "fields": [] },
    "expand": { "label": "Hydrate items", "fields": [] },
    "resolve": { "label": "Resolve value", "fields": [] },
    "transform": { "label": "Fixed transform", "fields": [] },
    "filter": { "label": "Filter JSON", "fields": [] },
    "map": { "label": "Map items", "fields": [] },
    "fallback": { "label": "Fallback", "fields": [] },
    "sample": { "label": "Sample", "fields": [] }
  },
  "pagination": {
    "none": { "fields": [] },
    "next_url": { "fields": [] },
    "cursor": { "fields": [] },
    "page": { "fields": [] },
    "date": { "fields": [] },
    "link_header": { "fields": [] },
    "high_water": { "fields": [] }
  },
  "mapping": [],
  "conditions": { "operators": [] },
  "transforms": [],
  "auth": {},
  "triggers": [],
  "content_modes": []
}
```

Each field descriptor:

```json
{
  "key": "has_more",
  "label": "Has-more path",
  "kind": "path",
  "required": false,
  "default": null,
  "help": "Path in the step output that reports another page.",
  "placeholder": "data.page_info.has_next_page",
  "options": [],
  "item": null,
  "minimum": null,
  "maximum": null
}
```

Completeness is enforced by tests: every step variant and editable serde field
must appear in the schema, and every schema key must exist in Rust. A drift test
fails if a field is added to the pipeline schema without editor metadata.

The editor may cache this schema for the session. It must fail visibly if the
schema version is unsupported.

## 6. Editing primitives

Build one small set of reusable controls. These controls are the only place
that knows about free-form values.

### 6.1 Scalars

- `text`, `textarea`, `number`, `boolean`, `select`, `date`, `regex`.
- Required badge, placeholder, help text, min/max.
- Inline error under the control.

### 6.2 Lists

- `string_list`: chip input with add, remove, reorder.
- `list`: repeated rows of a nested field descriptor.
- `step_reference_list`: multi-select of earlier step ids.
- Empty state and “add first item” action.

### 6.3 Path and template fields

- `path`: text input with:
  - a variable picker for `config`, `cursor`, `backfill`, `steps`, `page`,
    `limit`, `now`, `today`;
  - suggestions from the latest trace output for the selected step;
  - a “copy path” action from trace rows;
  - JSON Pointer support.
- `template`: same controls, with a token builder that inserts `{path}` into a
  literal string and escapes literal braces as `{{` / `}}`.
- `regex`: pattern input, flags are fixed, live compilation validation via
  server validation.

### 6.4 Generic JSON tree

Opaque values such as `http.query`, `http.body`, and transform params use a
structured tree editor, not a raw textarea by default:

- object/array root;
- add/remove/duplicate key;
- change value type: string, number, boolean, null, object, array;
- string values can be literal or template tokens;
- collapse/expand nested branches;
- optional “paste JSON” dialog for bulk import, followed by tree editing;
- optional “view JSON” read-only dialog.

This covers GraphQL bodies (`query` string plus `variables` object) and any
future fixed step parameters without adding per-connector UI.

### 6.5 Condition list

Used by `filter` and media filters:

- rows of path, operator, value;
- operator-specific value control:
  - boolean/select/number for equals comparisons;
  - string list for `in` / `not_in`;
  - regex builder for `regex`;
  - no value for `exists` / `not_exists`;
- `all` / `any` mode;
- add, remove, duplicate, reorder;
- help text copied from the editor schema.

### 6.6 Step references

- `step_reference`: select from earlier steps only.
- The editor shows the step type and output kind.
- Forward references and self-references are impossible to select.
- Renaming a step updates references or offers a controlled rename preview.

## 7. Step inspectors

The pipeline editor is a vertical sequence of step cards. Each card shows id,
type, source step, and a compact summary. Selecting a card opens its inspector.

Add-step menu groups:

- Fetch: HTTP request, Feed read.
- Hydrate and resolve: Hydrate items, Resolve value, Fixed transform.
- Shape: Filter JSON, Map items.
- Control: Fallback, Sample.

No source/site names appear in the add-step menu.

### 7.1 `http`

Fields:

- id, method GET/POST;
- URL (template);
- query tree;
- POST body tree, hidden for GET;
- parse mode json/text/html;
- auth editor;
- response size limit.

### 7.2 `feed`

- id, URL template, parse mode is fixed feed parsing;
- static tags;
- default language;
- response size limit.

### 7.3 `expand`

- id, from step;
- URL template with an `{item}` helper and variable picker;
- concurrency slider; max items; skip nulls;
- explanation of partial-failure warnings and all-failure errors.

### 7.4 `resolve`

- id, from value path;
- fetch URL template;
- extraction type selector:
  - JSON path;
  - regex pattern plus capture group;
  - URL part selector;
- auth editor;
- parse mode;
- optional transform plus params tree;
- first-match toggle.

### 7.5 `transform`

- id, from value path;
- transform select from the registry;
- dynamic params form generated from the transform schema;
- unknown-transform errors shown inline.

### 7.6 `filter`

- id, from step JSON;
- optional array path;
- condition list;
- mode all/any.

### 7.7 `map`

Use a dedicated mapping inspector with sections, not one long list:

- Identity: items path, id path, id template;
- Title and URL: title path/template/fallbacks, URL path/template/fallbacks;
- Content: published, author, author URL, summary, content, format;
- Classification: tags, extra tags, separator, language detection, default
  language, score, comments;
- Media: media path, URL/preview/alt/dimensions, media filter conditions,
  sensitivity conditions;
- Safety: content warning, sensitive-media path, sensitive values;
- Grouping: dedupe URL path/template;
- Source labels: static tags.

Every mapping field gets a control, including all fallback lists, media filter
modes, and language-detect options.

### 7.8 `fallback`

- id, trigger checklist;
- ordered branch list;
- each branch is a nested step list using the same step editor;
- branch summary shows the final output step;
- add branch, duplicate branch, reorder, delete;
- validation explains why a branch cannot satisfy the pipeline final-step rule.

### 7.9 `sample`

- id, samples;
- source step multi-select;
- optional seed;
- explanation of per-source sampling and cross-step dedupe.

## 8. Pipeline-level inspectors

### 8.1 Pagination

Pagination type selector: none, next URL, cursor, page, date, link header, high
water. The inspector renders only the fields for that type:

- next URL: from, path, max pages;
- cursor: from, cursor path, parameter name, has-more path, cursor key;
- page: from, parameter, start, has-more path, max pages;
- date: from, parameter, date path, cursor key, step days, minimum date;
- link header: from, relation, max pages;
- high water: from, value path, cursor key, direction, compare mode, update mode,
  has-more path, max pages.

### 8.2 Backfill

- “Same as pagination” toggle;
- otherwise the same pagination inspector with a backfill label;
- explicit warning when scheduled and backfill modes differ.

### 8.3 Limits and output

- max steps, requests, items, fan-out, response bytes, total bytes, duration;
- content mode article/media;
- defaults displayed as placeholders rather than forcing every value.

## 9. Validation and trace

### 9.1 Validation

- Validate on save, on explicit Validate, and debounced after structural edits.
- Server is authoritative.
- Errors are displayed twice:
  - inline on the owning field/step;
  - in the Health pane as a clickable list.
- A step card gets an error badge and summary.
- Save is blocked only by errors, not warnings.
- Network validation never runs on every keystroke.

### 9.2 Trace

Extend the trace endpoint with structured, bounded output previews:

```json
{
  "steps": [
    {
      "id": "page",
      "type": "http",
      "items": null,
      "host": "api.example.com",
      "status": 200,
      "warnings": [],
      "output_preview": {}
    }
  ],
  "items": [],
  "warnings": []
}
```

- Preview is capped (for example 16 KB per step) and never persisted.
- Secrets, authorization headers, credential ids, and full request headers are
  never included.
- The Health pane shows step order, item counts, status, warnings, cursor
  before/after, and the first three mapped items.
- Each JSON preview node gets “use as path” actions that insert the correct
  path into the currently focused path field.
- Trace cannot write items or cursors.

### 9.3 Drafts

- Keep the in-memory draft while navigating outline sections.
- Persist a draft per source id (or “new”) in module storage for crash recovery.
- Show “Restore draft / discard” when reopening.
- Confirm before closing with unsaved changes.
- Applying an example or importing JSON replaces the draft only after
  confirmation.

## 10. Examples and templates

- Rename the UI concept from “templates” to “examples.”
- `GET /api/v1/meta` exposes examples with:
  - id, label, description, family, content mode, default interval;
  - full example pipeline document;
  - sample source metadata (name, labels, params).
- The Examples dropdown pre-fills the entire editor.
- Applying an example never creates a hidden dependency on that example.
- Template builders remain only for:
  - the Examples catalog;
  - the migration tool;
  - test fixtures.
- No example-specific form is rendered.

## 11. API changes

Add:

- `GET /api/v1/pipeline/editor-schema` — editor metadata.
- `POST /api/v1/sources/pipeline/build` — already exists; keep for example
  previews and migration.
- Extend `POST /api/v1/sources/pipeline/trace` with `include_outputs` and
  bounded `output_preview`.
- `POST /api/v1/sources` / `PATCH` accept a full pipeline config.
- `POST /api/v1/mcp/catalog` returns examples and the editor schema reference.
- MCP `create_source` accepts either a full pipeline or template params during
  migration only; new agent guidance uses full pipelines or examples.

Remove later:

- `source_kinds`, `source_presets`, and `source_examples` from `/api/v1/meta`.
- The template-derived source-kind bridge in `catalog.rs`.
- Old source-modal field generation and connector selector code.

## 12. File plan

Backend:

- `backend/src/pipeline/editor.rs` — editor schema definitions and completeness
  tests.
- `backend/src/http.rs` — editor schema endpoint; trace previews; structured
  validation errors if needed.
- `backend/src/pipeline/runner.rs` — bounded trace output previews.
- `backend/src/adapters/pipeline.rs` — structured validation error conversion.

UI:

- `ui/source-editor.js` — editor state, draft handling, schema-driven forms,
  step list, validation/trace.
- `ui/source-editor.css` — editor layout and controls.
- `ui/index.html` — full-height editor shell replacing the source modal.
- `ui/app.js` — open/save/edit wiring only; no connector UI.
- `ui/pipeline-editor.test.mjs` — pure-function tests for step ids, references,
  draft serialization, and JSON tree conversion (Node, no browser dependency).

## 13. Implementation phases

### 11.1 Editor schema contract

- [x] Add `pipeline/editor.rs` with step, pagination, mapping, condition,
  transform, auth, trigger, and limit metadata.
- [x] Add completeness tests against schema types.
- [x] Add `GET /api/v1/pipeline/editor-schema`.
- [x] Add example pipeline documents to `pipeline_templates` metadata.
- [x] Keep the existing UI working during this phase.

Acceptance: every pipeline schema field appears in editor metadata; no UI
dependence on connector names.

### 11.2 Editor shell and draft state

- [x] Replace the source modal with a full-height editor.
- [x] Basics, outline, inspector, health panes.
- [x] Examples dropdown with confirmation.
- [x] Draft save/restore and unsaved-change guard.
- [x] Save/validate/trace wiring against existing endpoints.

Acceptance: a source can be created and edited using only the shell and scalar
fields; opening/closing preserves drafts.

### 11.3 Step list and simple step inspectors

- [x] Step cards, add menu, reorder, duplicate, delete, id validation.
- [x] Inspectors for http, feed, expand, transform, filter, sample.
- [x] Step-reference pickers respecting ordering.
- [x] JSON tree editor for query/body/params.

Acceptance: all non-nested steps are fully editable without raw JSON.

### 11.4 Mapping and auth inspectors

- [x] All mapping sections and fields.
- [x] Condition list control.
- [x] Media filter and language detect controls.
- [x] Auth provider/credential/injection editor.
- [x] Resolve extract/transform inspector.
- [x] Fallback branch editor and mapping final-step checks.

Acceptance: every mapping and auth field is editable; fallback branches use the
same step editor.

### 11.5 Pagination, backfill, limits, output

- [x] All seven pagination modes.
- [x] Backfill copy/override behavior.
- [x] Limits and output controls.
- [x] Inline completion and warnings.

Acceptance: every pagination and limit field is editable; validation matches the
backend schema.

### 11.6 Trace-powered path picker and health

- [x] Bounded trace output previews.
- [x] Step timeline and warnings.
- [x] “Use as path” from trace nodes.
- [x] Clickable validation errors focused to the owning field.
- [x] Redaction tests.

Acceptance: path fields can be filled from a trace; no secret or header data
appears in trace output.

### 11.7 Remove the old dialog and compatibility bridge

- [x] Delete connector selector and template-generated field code.
- [x] Remove `source_kinds`, `source_presets`, and `source_examples` from meta.
- [x] Remove `catalog.rs` bridge.
- [x] Update CUSTOM_SOURCES/DESIGN/README/MCP guidance.
- [x] Run full checks and live smoke tests.

Acceptance: one editor handles all sources; no connector list or per-site form
remains in the UI.

## 14. Testing

Backend:

- editor schema completeness and versioning;
- trace preview bounds and redaction;
- structured validation errors;
- examples build and validate;
- full pipeline create/update round trips.

UI pure functions (Node):

- step id generation and uniqueness;
- reference validation;
- JSON tree <-> value conversion;
- mapping draft <-> pipeline conversion;
- draft serialization and restore;
- condition operator/value defaults.

Browser smoke:

- new source from each example family;
- add/reorder/delete every step type;
- edit every pagination mode;
- mapping fallback lists and media filters;
- fallback branches;
- validation error focus;
- trace and path insertion;
- save, reload, edit, duplicate;
- mobile/narrow layout;
- no secret leakage in trace or errors.

## 15. Decisions and recommendations

1. **Full page or modal?**
   Recommendation: full-height editor surface. A modal cannot hold a pipeline
   editor comfortably.

2. **Can raw JSON be removed?**
   No. Keep import/export of the entire pipeline and read-only JSON view, plus
   optional paste-to-tree. It is not the primary editing surface.

3. **Should examples write into `params`?**
   Recommendation: examples are full pipeline documents. Keep `template` as a
   label; do not rebuild from example fields.

4. **How much schema metadata lives in Rust?**
   All field lists, labels, help, enums, defaults, and transform parameters.
   JavaScript renders descriptors; it does not duplicate the pipeline schema.

5. **How should step IDs work?**
   Auto-generate from type and action (`http-page`, `expand-stories`,
   `map-items`), keep them editable, and update references on rename with a
   preview.

6. **How should trace output be exposed?**
   Bounded per-step JSON previews on explicit trace only, never persisted, with
   structured redaction. This is necessary for usable path and query builders.

7. **Should path fields be free text?**
   Yes, with suggestions and trace insertion. Paths are data-dependent, so a
   closed dropdown cannot cover every source.

8. **Should the editor support unknown future fields?**
   The JSON import view and generic JSON tree preserve unknown values, but the
   backend schema validates them. The editor warns when a pipeline uses a field
   the editor schema does not know.

## 16. Out of scope

- Release, tag, module index, or version bump until explicitly requested.
- A drag-and-drop graph canvas.
- Sharing examples between machines.
- A marketplace for user examples.
- Editing the source templates themselves from the browser.
