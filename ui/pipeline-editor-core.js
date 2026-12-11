(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.FeedEditorCore = api;
})(typeof globalThis !== "undefined" ? globalThis : this, function () {
  "use strict";

  const STEP_LABELS = {
    http: "HTTP request",
    feed: "Feed read",
    expand: "Hydrate items",
    resolve: "Resolve value",
    transform: "Fixed transform",
    filter: "Filter JSON",
    map: "Map items",
    fallback: "Fallback",
    sample: "Sample",
  };

  const FINAL_STEP_TYPES = new Set(["map", "feed", "fallback", "sample"]);

  const deepClone = (value) => {
    if (value === undefined) return undefined;
    return JSON.parse(JSON.stringify(value));
  };

  const slugify = (value) => {
    const text = String(value || "")
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, "-")
      .replace(/^-+|-+$/g, "");
    return text.slice(0, 48) || "step";
  };

  const uniqueId = (base, taken) => {
    const used = new Set(taken || []);
    const root = slugify(base);
    if (!used.has(root)) return root;
    let index = 2;
    while (used.has(`${root}-${index}`)) index += 1;
    return `${root}-${index}`;
  };

  const stepType = (step) => (step && typeof step.type === "string" ? step.type : "");

  const stepLabel = (step) => STEP_LABELS[stepType(step)] || "Step";

  const stepId = (step) => (step && typeof step.id === "string" ? step.id : "");

  const stepSummary = (step) => {
    if (!step) return "";
    const id = stepId(step) || "unnamed";
    switch (stepType(step)) {
      case "http":
        return `${id} · ${String(step.method || "get").toUpperCase()} ${shortUrl(step.url)}`;
      case "feed":
        return `${id} · ${shortUrl(step.url)}`;
      case "expand":
        return `${id} · ${step.from || "?"} → hydrate ${step.max_items || "all"}`;
      case "resolve":
        return `${id} · ${step.from || "?"} → ${step.extract?.type || "json"}`;
      case "transform":
        return `${id} · ${step.from || "?"} → ${step.transform || "transform"}`;
      case "filter":
        return `${id} · ${step.from || "?"} · ${(step.where || []).length} condition(s)`;
      case "map":
        return `${id} · ${step.from || "?"} → items`;
      case "fallback":
        return `${id} · ${(step.branches || []).length} branch(es)`;
      case "sample":
        return `${id} · ${(step.from || []).length} source(s) × ${step.samples || 2}`;
      default:
        return id;
    }
  };

  const shortUrl = (value) => {
    const text = String(value || "");
    if (!text) return "(no URL)";
    try {
      const parsed = new URL(text);
      return `${parsed.host}${parsed.pathname}`.slice(0, 48);
    } catch {
      return text.slice(0, 48);
    }
  };

  const seenStepIds = (steps, index = Infinity) =>
    (steps || [])
      .slice(0, Math.max(0, Math.min(index, (steps || []).length)))
      .map(stepId)
      .filter(Boolean);

  const finalStepIsValid = (steps) => {
    const last = (steps || [])[(steps || []).length - 1];
    return Boolean(last && FINAL_STEP_TYPES.has(stepType(last)));
  };

  const defaultCondition = () => ({
    path: "",
    op: "exists",
    value: null,
    case_insensitive: false,
  });

  const operatorValueKind = (op) => {
    switch (op) {
      case "exists":
      case "not_exists":
        return "none";
      case "in":
      case "not_in":
        return "string_list";
      case "length_gt":
      case "length_lt":
        return "number";
      case "regex":
        return "regex";
      case "gt":
      case "gte":
      case "lt":
      case "lte":
        return "scalar";
      default:
        return "scalar";
    }
  };

  const conditionValueText = (condition) => {
    const op = condition?.op || "exists";
    const value = condition?.value;
    const kind = operatorValueKind(op);
    if (kind === "none") return "";
    if (kind === "string_list") {
      return Array.isArray(value) ? value.map((entry) => String(entry)).join("\n") : "";
    }
    if (value === null || value === undefined) return "";
    if (typeof value === "string") return value;
    return JSON.stringify(value);
  };

  const conditionValueFromEditor = (op, text, valueType = "string") => {
    const kind = operatorValueKind(op);
    if (kind === "none") return null;
    const raw = String(text ?? "");
    if (kind === "string_list") {
      return raw
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean);
    }
    if (kind === "number" || valueType === "number") {
      const number = Number(raw);
      return Number.isFinite(number) ? number : raw;
    }
    if (valueType === "boolean") return raw === "true";
    if (valueType === "null") return null;
    if (valueType === "json") return parseJsonLoose(raw);
    return raw;
  };

  const conditionValueType = (condition) => {
    const value = condition?.value;
    if (value === null) return "null";
    if (typeof value === "boolean") return "boolean";
    if (typeof value === "number") return "number";
    if (Array.isArray(value)) return "array";
    return "string";
  };

  const parseJsonLoose = (text) => {
    const raw = String(text ?? "").trim();
    if (!raw) return "";
    try {
      return JSON.parse(raw);
    } catch {
      return raw;
    }
  };

  const parseJsonStrict = (text) => {
    const raw = String(text ?? "").trim();
    if (!raw) throw new Error("JSON is empty.");
    return JSON.parse(raw);
  };

  const jsonType = (value) => {
    if (value === null) return "null";
    if (Array.isArray(value)) return "array";
    return typeof value === "object" ? "object" : typeof value;
  };

  const convertJsonValue = (value, type) => {
    switch (type) {
      case "string":
        return typeof value === "string" ? value : value == null ? "" : String(value);
      case "number": {
        const number = Number(value);
        return Number.isFinite(number) ? number : 0;
      }
      case "boolean":
        return value === true || value === "true";
      case "null":
        return null;
      case "array":
        return Array.isArray(value) ? value : value == null ? [] : [value];
      case "object":
        return value && typeof value === "object" && !Array.isArray(value) ? value : {};
      default:
        return value;
    }
  };

  const collectPaths = (value, prefix = "", depth = 0, output = []) => {
    if (output.length >= 80 || depth > 4) return output;
    if (value && typeof value === "object" && !Array.isArray(value)) {
      for (const [key, child] of Object.entries(value)) {
        const path = prefix ? `${prefix}.${key}` : key;
        output.push(path);
        collectPaths(child, path, depth + 1, output);
        if (output.length >= 80) break;
      }
    } else if (Array.isArray(value)) {
      const path = prefix ? `${prefix}.0` : "0";
      if (prefix) output.push(path);
      if (value.length) collectPaths(value[0], path, depth + 1, output);
    }
    return output;
  };

  const draftKey = (sourceId) => `feed.source-editor.draft.${sourceId || "new"}`;

  const serializeDraft = (draft) =>
    JSON.stringify({
      version: 1,
      saved_at: new Date().toISOString(),
      ...draft,
    });

  const parseDraft = (raw) => {
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw);
      if (!parsed || typeof parsed !== "object" || !parsed.pipeline) return null;
      return parsed;
    } catch {
      return null;
    }
  };

  const pipelinesEqual = (left, right) =>
    JSON.stringify(left || null) === JSON.stringify(right || null);

  const stepReferenceFields = (step) => {
    const fields = [];
    if (!step) return fields;
    if (["expand", "resolve", "transform", "filter", "map"].includes(stepType(step))) {
      fields.push("from");
    }
    return fields;
  };

  const renameStepReferences = (pipeline, oldId, newId) => {
    if (!pipeline || !oldId || !newId || oldId === newId) return 0;
    let count = 0;
    const rename = (value) => {
      if (typeof value === "string" && value.split(".")[0] === oldId) {
        count += 1;
        return `${newId}${value.slice(oldId.length)}`;
      }
      return value;
    };
    const walkStep = (step) => {
      for (const key of stepReferenceFields(step)) {
        step[key] = rename(step[key]);
      }
      if (Array.isArray(step.from)) {
        step.from = step.from.map(rename);
      }
      if (stepType(step) === "fallback") {
        for (const branch of step.branches || []) {
          for (const branchStep of branch.steps || []) walkStep(branchStep);
        }
      }
    };
    for (const step of pipeline.steps || []) walkStep(step);
    for (const pagination of [pipeline.pagination, pipeline.backfill]) {
      if (pagination && typeof pagination.from === "string") {
        pagination.from = rename(pagination.from);
      }
    }
    return count;
  };

  const clearStepReferences = (pipeline, id) => {
    if (!pipeline || !id) return 0;
    let count = 0;
    const clear = (value) => {
      if (typeof value === "string" && value.split(".")[0] === id) {
        count += 1;
        return "";
      }
      return value;
    };
    const walkStep = (step) => {
      for (const key of stepReferenceFields(step)) step[key] = clear(step[key]);
      if (Array.isArray(step.from)) step.from = step.from.map(clear).filter(Boolean);
      if (stepType(step) === "fallback") {
        for (const branch of step.branches || []) {
          for (const branchStep of branch.steps || []) walkStep(branchStep);
        }
      }
    };
    for (const step of pipeline.steps || []) walkStep(step);
    for (const pagination of [pipeline.pagination, pipeline.backfill]) {
      if (pagination && typeof pagination.from === "string") {
        pagination.from = clear(pagination.from);
      }
    }
    return count;
  };

  const defaultStep = (type, id, from = "") => {
    switch (type) {
      case "http":
        return {
          type,
          id,
          method: "get",
          url: "",
          query: {},
          auth: null,
          parse: "json",
        };
      case "feed":
        return { type, id, url: "", static_tags: [] };
      case "expand":
        return {
          type,
          id,
          from,
          url: "",
          concurrency: 4,
          skip_nulls: true,
        };
      case "resolve":
        return {
          type,
          id,
          from,
          fetch: "",
          extract: { type: "json", path: "" },
          parse: "json",
          params: {},
          first: false,
        };
      case "transform":
        return { type, id, from, transform: "trim", params: {} };
      case "filter":
        return { type, id, from, where: [defaultCondition()], mode: "all" };
      case "map":
        return { type, id, from, mapping: {} };
      case "fallback":
        return {
          type,
          id,
          branches: [{ steps: [defaultStep("map", `${id}-items`, from)] }],
          on: ["http_error", "empty"],
        };
      case "sample":
        return {
          type,
          id,
          samples: 2,
          from: from ? [from] : [],
        };
      default:
        return { type, id };
    }
  };

  return {
    STEP_LABELS,
    FINAL_STEP_TYPES,
    deepClone,
    slugify,
    uniqueId,
    stepType,
    stepLabel,
    stepId,
    stepSummary,
    seenStepIds,
    finalStepIsValid,
    defaultCondition,
    operatorValueKind,
    conditionValueText,
    conditionValueFromEditor,
    conditionValueType,
    parseJsonLoose,
    parseJsonStrict,
    jsonType,
    convertJsonValue,
    collectPaths,
    draftKey,
    serializeDraft,
    parseDraft,
    pipelinesEqual,
    renameStepReferences,
    clearStepReferences,
    defaultStep,
  };
});
