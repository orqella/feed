import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const core = require("./pipeline-editor-core.js");

test("step ids are slugged and made unique", () => {
  assert.equal(core.slugify("HTTP Page!"), "http-page");
  assert.equal(core.slugify("   "), "step");
  assert.equal(core.uniqueId("page", []), "page");
  assert.equal(core.uniqueId("page", ["page"]), "page-2");
  assert.equal(core.uniqueId("page", ["page", "page-2"]), "page-3");
});

test("renameStepReferences updates steps, lists, nested branches, and pagination", () => {
  const pipeline = {
    steps: [
      { type: "http", id: "page", url: "https://example.com" },
      { type: "map", id: "items", from: "page.data", mapping: {} },
      {
        type: "fallback",
        id: "fallback",
        branches: [
          {
            steps: [
              { type: "filter", id: "filtered", from: "page.items", where: [] },
              { type: "map", id: "branch-items", from: "filtered", mapping: {} },
            ],
          },
        ],
      },
      { type: "sample", id: "sample", from: ["page", "items"], samples: 2 },
    ],
    pagination: { type: "next_url", from: "page", path: "next" },
    backfill: { type: "page", from: "page", param: "page" },
  };
  assert.equal(core.renameStepReferences(pipeline, "page", "page-a"), 5);
  assert.equal(pipeline.steps[1].from, "page-a.data");
  assert.equal(pipeline.steps[2].branches[0].steps[0].from, "page-a.items");
  assert.deepEqual(pipeline.steps[3].from, ["page-a", "items"]);
  assert.equal(pipeline.pagination.from, "page-a");
  assert.equal(pipeline.backfill.from, "page-a");
});

test("clearStepReferences removes direct and nested references", () => {
  const pipeline = {
    steps: [
      { type: "http", id: "page", url: "https://example.com" },
      { type: "map", id: "items", from: "page", mapping: {} },
      { type: "sample", id: "sample", from: ["page"], samples: 1 },
    ],
    pagination: { type: "next_url", from: "page", path: "next" },
    backfill: {},
  };
  assert.equal(core.clearStepReferences(pipeline, "page"), 3);
  assert.equal(pipeline.steps[1].from, "");
  assert.deepEqual(pipeline.steps[2].from, []);
  assert.equal(pipeline.pagination.from, "");
});

test("condition values convert between editor text and JSON", () => {
  assert.deepEqual(
    core.conditionValueFromEditor("in", "story\n job \n"),
    ["story", "job"]
  );
  assert.equal(core.conditionValueFromEditor("length_gt", "3"), 3);
  assert.equal(core.conditionValueFromEditor("equals", "true", "boolean"), true);
  assert.equal(core.conditionValueFromEditor("equals", "null", "null"), null);
  assert.equal(core.conditionValueFromEditor("exists", "ignored"), null);
  assert.equal(core.operatorValueKind("not_exists"), "none");
  assert.equal(core.operatorValueKind("regex"), "regex");
  assert.equal(core.conditionValueText({ op: "in", value: ["a", "b"] }), "a\nb");
  assert.equal(core.conditionValueText({ op: "equals", value: false }), "false");
});

test("json helpers convert values and collect trace paths", () => {
  assert.deepEqual(core.convertJsonValue("1", "number"), 1);
  assert.deepEqual(core.convertJsonValue("x", "array"), ["x"]);
  assert.deepEqual(core.convertJsonValue("x", "object"), {});
  assert.equal(core.jsonType([]), "array");
  assert.equal(core.jsonType(null), "null");
  assert.deepEqual(
    core.collectPaths({
      data: { page_info: { has_next_page: true }, items: [{ id: 1 }] },
    }),
    [
      "data",
      "data.page_info",
      "data.page_info.has_next_page",
      "data.items",
      "data.items.0",
      "data.items.0.id",
    ]
  );
});

test("drafts round-trip and reject invalid data", () => {
  const raw = core.serializeDraft({
    pipeline: { version: 1, steps: [] },
    template: "rss",
    meta: { name: "Example" },
  });
  const draft = core.parseDraft(raw);
  assert.equal(draft.template, "rss");
  assert.equal(draft.meta.name, "Example");
  assert.ok(draft.saved_at);
  assert.equal(core.parseDraft("{"), null);
  assert.equal(core.parseDraft(JSON.stringify({ version: 1 })), null);
  assert.equal(core.draftKey(null), "feed.source-editor.draft.new");
  assert.equal(core.draftKey("abc"), "feed.source-editor.draft.abc");
});

test("default steps can be created for every supported type", () => {
  for (const type of Object.keys(core.STEP_LABELS)) {
    const step = core.defaultStep(type, `${type}-step`, "page");
    assert.equal(step.type, type);
    assert.equal(step.id, `${type}-step`);
  }
  assert.deepEqual(core.defaultStep("sample", "sample", "items").from, ["items"]);
  assert.equal(core.defaultStep("fallback", "fallback", "page").branches.length, 1);
  assert.equal(core.finalStepIsValid([{ type: "map" }]), true);
  assert.equal(core.finalStepIsValid([{ type: "http" }]), false);
  assert.deepEqual(core.seenStepIds([{ id: "a" }, { id: "b" }], 1), ["a"]);
});
