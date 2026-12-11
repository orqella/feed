(function (root) {
  "use strict";

  const core = root.FeedEditorCore;
  if (!core) throw new Error("FeedEditorCore is missing");

  const $ = (id) => document.getElementById(id);

  const node = (tag, className, text) => {
    const element = document.createElement(tag);
    if (className) element.className = className;
    if (text !== undefined) element.textContent = text;
    return element;
  };

  const button = (label, className = "button ghost small") => {
    const element = node("button", className, label);
    element.type = "button";
    return element;
  };

  const option = (value, label) => {
    const element = document.createElement("option");
    element.value = value;
    element.textContent = label;
    return element;
  };

  const input = (type = "text") => {
    const element = document.createElement("input");
    element.type = type;
    return element;
  };

  const sameSelection = (left, right) =>
    JSON.stringify(left || null) === JSON.stringify(right || null);

  const selectionLabel = (selection) => {
    if (!selection) return "";
    switch (selection.kind) {
      case "basics":
        return "Source basics";
      case "pagination":
        return "Pagination";
      case "backfill":
        return "Backfill";
      case "limits":
        return "Limits";
      case "output":
        return "Output";
      case "step":
        return `step-${selection.index}`;
      case "branchStep":
        return `branch-${selection.fallbackIndex}-${selection.branchIndex}-${selection.stepIndex}`;
      default:
        return "";
    }
  };

  class SourceEditor {
    constructor(options) {
      this.options = options;
      this.root = $("feed-source-editor");
      this.outline = $("feed-editor-outline");
      this.inspector = $("feed-editor-inspector");
      this.health = $("feed-editor-health");
      this.status = $("feed-editor-status");
      this.schema = null;
      this.schemaError = null;
      this.source = null;
      this.duplicate = false;
      this.pipeline = null;
      this.template = null;
      this.params = {};
      this.credentialId = "";
      this.meta = this.emptyMeta();
      this.selection = { kind: "basics" };
      this.errors = [];
      this.traceResult = null;
      this.tracePaths = [];
      this.pendingDraft = null;
      this.dirty = false;
      this.backfillLinked = false;
      this.lastPath = null;
      this.savedSnapshot = "";
      this.draftTimer = null;
      this.validationTimer = null;
      this.uid = 0;
      this.wire();
    }

    emptyMeta() {
      return {
        name: "",
        labels: [],
        folderId: "",
        intervalMinutes: 30,
        retentionDays: "",
        enabled: true,
        hidden: false,
      };
    }

    wire() {
      $("feed-editor-close")?.addEventListener("click", () => this.close());
      $("feed-editor-validate")?.addEventListener("click", () => this.validate());
      $("feed-editor-trace")?.addEventListener("click", () => this.trace());
      $("feed-editor-save")?.addEventListener("click", () => this.save());
      $("feed-editor-delete")?.addEventListener("click", () => this.remove());
      $("feed-editor-health-toggle")?.addEventListener("click", () => {
        this.root.classList.toggle("show-health");
      });
      $("feed-editor-export")?.addEventListener("click", () => this.exportJson());
      $("feed-editor-import")?.addEventListener("click", () => $("feed-editor-import-file")?.click());
      $("feed-editor-import-file")?.addEventListener("change", (event) => this.importJson(event));
      $("feed-editor-examples")?.addEventListener("change", (event) => {
        const id = event.target.value;
        event.target.value = "";
        if (id) this.applyExample(id);
      });
      $("feed-editor-quick-add")?.addEventListener("change", (event) => {
        const type = event.target.value;
        event.target.value = "";
        if (type) this.addStep(type);
      });
      document.addEventListener("keydown", (event) => {
        if (event.key === "Escape" && !this.root.hidden) {
          event.preventDefault();
          this.close();
        }
      });
    }

    async ensureSchema() {
      if (this.schema) return this.schema;
      if (this.schemaError) throw this.schemaError;
      try {
        const schema = await this.options.api("GET", "/api/v1/pipeline/editor-schema");
        if (!schema || schema.version !== 1 || !Array.isArray(schema.steps)) {
          throw new Error("The pipeline editor schema is not supported by this backend.");
        }
        this.schema = schema;
        this.renderExamples();
        return schema;
      } catch (error) {
        this.schemaError = error;
        throw error;
      }
    }

    defaultPipeline() {
      const limits = {};
      for (const field of this.schema?.limits || []) {
        if (field.default !== undefined) limits[field.key] = field.default;
      }
      return {
        version: 1,
        steps: [],
        pagination: { type: "none" },
        backfill: { type: "none" },
        limits,
        output: { content_mode: "article" },
      };
    }

    normalizePipeline(raw) {
      let value = raw;
      if (typeof value === "string") {
        try {
          value = JSON.parse(value);
        } catch {
          value = null;
        }
      }
      if (!value || typeof value !== "object" || Array.isArray(value)) {
        return this.defaultPipeline();
      }
      const pipeline = core.deepClone(value);
      pipeline.version = pipeline.version || 1;
      pipeline.steps = Array.isArray(pipeline.steps) ? pipeline.steps : [];
      if (!pipeline.pagination || typeof pipeline.pagination !== "object") {
        pipeline.pagination = { type: "none" };
      }
      if (!pipeline.pagination.type) pipeline.pagination.type = "none";
      if (!pipeline.backfill || typeof pipeline.backfill !== "object") {
        pipeline.backfill = { type: "none" };
      }
      if (!pipeline.backfill.type) pipeline.backfill.type = "none";
      if (!pipeline.limits || typeof pipeline.limits !== "object") pipeline.limits = {};
      const defaults = this.defaultPipeline().limits;
      for (const [key, defaultValue] of Object.entries(defaults)) {
        if (pipeline.limits[key] === undefined) pipeline.limits[key] = defaultValue;
      }
      if (!pipeline.output || typeof pipeline.output !== "object") {
        pipeline.output = { content_mode: "article" };
      }
      if (!pipeline.output.content_mode) pipeline.output.content_mode = "article";
      return pipeline;
    }

    snapshot() {
      return {
        pipeline: this.pipeline,
        template: this.template,
        params: this.params,
        credentialId: this.credentialId,
        meta: this.meta,
      };
    }

    async open(source = null, { duplicate = false } = {}) {
      await this.ensureSchema();
      const context = this.options.getContext?.() || {};
      this.source = duplicate ? null : source;
      this.duplicate = Boolean(duplicate);
      this.origin = source;
      this.selection = { kind: "basics" };
      this.errors = [];
      this.traceResult = null;
      this.tracePaths = [];
      this.pendingDraft = null;
      this.schemaError = null;

      let pipeline = null;
      if (source && source.config?.pipeline) {
        pipeline = source.config.pipeline;
      } else if (source && source.template) {
        pipeline = await this.buildFromTemplate(source.template, source.config?.params || {}).catch(
          () => null
        );
      }
      this.pipeline = this.normalizePipeline(pipeline || this.defaultPipeline());
      this.template = source?.template || null;
      this.params = core.deepClone(source?.config?.params || {});
      this.credentialId = source?.config?.credential_id || "";
      const example = this.example(this.template);
      const intervalSeconds =
        source?.interval_seconds ||
        example?.interval_seconds ||
        example?.default_interval_seconds ||
        1800;
      this.meta = {
        name: source ? (duplicate ? `${source.name} copy` : source.name) : "",
        labels: duplicate ? [] : [...(source?.labels || [])],
        folderId: duplicate ? "" : source?.folder_id || "",
        intervalMinutes: Math.max(1, Math.round(Number(intervalSeconds) / 60)),
        retentionDays: duplicate ? "" : source?.retention_days || "",
        enabled: source ? Boolean(source.enabled) : true,
        hidden: duplicate ? false : Boolean(source?.hidden),
      };
      this.backfillLinked =
        this.pipeline.pagination.type !== "none" &&
        core.pipelinesEqual(this.pipeline.pagination, this.pipeline.backfill);
      this.savedSnapshot = JSON.stringify(this.snapshot());
      this.dirty = false;

      const draft = this.readDraft();
      if (draft) {
        this.pendingDraft = draft;
      }

      $("feed-editor-eyebrow").textContent = duplicate
        ? "Duplicate source"
        : this.source
          ? "Edit source"
          : "New source";
      this.root.hidden = false;
      document.body.classList.add("feed-editor-open");
      this.render();
      $("feed-editor-title")?.focus?.();
    }

    async buildFromTemplate(template, params) {
      const built = await this.options.api("POST", "/api/v1/sources/pipeline/build", {
        template,
        params,
      });
      return built?.pipeline || null;
    }

    example(id) {
      return (this.schema?.examples || []).find((entry) => entry.id === id) || null;
    }

    close({ force = false } = {}) {
      if (this.root.hidden) return;
      if (!force && (this.dirty || this.isDirty())) {
        this.options
          .showConfirm({
            title: "Close the pipeline editor?",
            message: "You have unsaved changes. Close and keep the draft for later?",
            confirmLabel: "Close with draft",
            danger: false,
          })
          .then((confirmed) => {
            if (confirmed) this.closeWithDraft();
          });
        return;
      }
      this.finishClose();
    }

    closeWithDraft() {
      this.saveDraft();
      this.finishClose();
    }

    finishClose() {
      this.root.hidden = true;
      document.body.classList.remove("feed-editor-open");
      this.source = null;
      this.duplicate = false;
      this.pipeline = null;
      this.pendingDraft = null;
      this.savedSnapshot = "";
      this.dirty = false;
      this.errors = [];
      this.traceResult = null;
      window.clearTimeout(this.validationTimer);
      this.options.onClose?.();
    }

    isDirty() {
      return Boolean(this.savedSnapshot) && JSON.stringify(this.snapshot()) !== this.savedSnapshot;
    }

    markDirty({ outline = true } = {}) {
      this.dirty = true;
      if (outline) this.renderOutline();
      this.scheduleDraft();
    }

    scheduleDraft() {
      window.clearTimeout(this.draftTimer);
      this.draftTimer = window.setTimeout(() => this.saveDraft(), 350);
    }

    scheduleValidation() {
      window.clearTimeout(this.validationTimer);
      this.validationTimer = window.setTimeout(() => {
        if (this.root.hidden || !this.pipeline?.steps?.length) return;
        this.validate({ quiet: true });
      }, 900);
    }

    draftStorageKey() {
      return core.draftKey(this.source?.id || null);
    }

    readDraft() {
      try {
        const raw = window.localStorage.getItem(this.draftStorageKey());
        const draft = core.parseDraft(raw);
        if (!draft) return null;
        if ((draft.source_id || null) !== (this.source?.id || null)) return null;
        return draft;
      } catch {
        return null;
      }
    }

    saveDraft() {
      if (!this.pipeline) return;
      try {
        window.localStorage.setItem(
          this.draftStorageKey(),
          core.serializeDraft({
            source_id: this.source?.id || null,
            ...this.snapshot(),
          })
        );
      } catch {
        // Drafts are best-effort; the editor still works without local storage.
      }
    }

    clearDraft() {
      try {
        window.localStorage.removeItem(this.draftStorageKey());
      } catch {
        // Ignore storage failures.
      }
    }

    restoreDraft() {
      const draft = this.pendingDraft;
      if (!draft) return;
      this.pipeline = this.normalizePipeline(draft.pipeline);
      this.template = draft.template || null;
      this.params = core.deepClone(draft.params || {});
      this.credentialId = draft.credentialId || "";
      this.meta = { ...this.emptyMeta(), ...(draft.meta || {}) };
      this.backfillLinked =
        this.pipeline.pagination.type !== "none" &&
        core.pipelinesEqual(this.pipeline.pagination, this.pipeline.backfill);
      this.pendingDraft = null;
      this.dirty = true;
      this.selection = { kind: "basics" };
      this.render();
      this.setStatus("Draft restored. Save to keep it.", "good");
    }

    discardDraft() {
      this.pendingDraft = null;
      this.clearDraft();
      this.render();
    }

    setStatus(message, tone = "") {
      if (!this.status) return;
      this.status.textContent = message;
      this.status.dataset.tone = tone;
    }

    config() {
      const mode = this.pipeline?.output?.content_mode || "article";
      return {
        pipeline: this.pipeline,
        template: this.template || null,
        params: this.params || {},
        credential_id: this.credentialId || null,
        content_mode: mode,
      };
    }

    render() {
      if (!this.root || !this.schema) return;
      const title = this.source
        ? this.source.name
        : this.duplicate && this.origin
          ? `Copy of ${this.origin.name}`
          : this.meta.name || "Add source";
      $("feed-editor-title").textContent = title;
      $("feed-editor-save").textContent = this.source ? "Save changes" : "Create source";
      $("feed-editor-delete").hidden = !this.source || this.duplicate;
      this.renderOutline();
      this.renderInspector();
      this.renderHealth();
    }

    renderExamples() {
      const quickAdd = $("feed-editor-quick-add");
      if (quickAdd && this.schema) {
        quickAdd.replaceChildren(option("", "Step…"));
        const groups = new Map();
        for (const step of this.schema.steps) {
          if (!groups.has(step.group)) groups.set(step.group, []);
          groups.get(step.group).push(step);
        }
        for (const [group, steps] of groups) {
          const groupElement = document.createElement("optgroup");
          groupElement.label = this.groupLabel(group);
          for (const step of steps) groupElement.append(option(step.id, step.label));
          quickAdd.append(groupElement);
        }
      }
      const select = $("feed-editor-examples");
      if (!select || !this.schema) return;
      const examples = this.schema.examples || [];
      const groups = new Map();
      for (const example of examples) {
        const family = example.family || "Examples";
        if (!groups.has(family)) groups.set(family, []);
        groups.get(family).push(example);
      }
      select.replaceChildren(option("", "Choose an example…"));
      for (const [family, entries] of groups) {
        const group = document.createElement("optgroup");
        group.label = family;
        for (const example of entries) {
          const entry = option(example.id, example.label);
          entry.title = example.description;
          group.append(entry);
        }
        select.append(group);
      }
    }

    renderOutline() {
      if (!this.outline) return;
      this.outline.replaceChildren();
      const addSection = (title) => {
        const heading = node("p", "feed-editor-outline-title", title);
        this.outline.append(heading);
      };
      const addItem = (label, selection, extraClass = "") => {
        const item = button(label, `feed-editor-outline-item ${extraClass}`.trim());
        item.dataset.selection = selectionLabel(selection);
        if (sameSelection(this.selection, selection)) item.classList.add("is-active");
        item.addEventListener("click", () => this.select(selection));
        this.outline.append(item);
        return item;
      };

      addSection("Source");
      addItem("Basics", { kind: "basics" });

      addSection("Steps");
      if (!this.pipeline.steps.length) {
        this.outline.append(
          node("p", "small muted feed-editor-outline-empty", "No steps yet. Add one below.")
        );
      }
      this.pipeline.steps.forEach((step, index) => {
        const item = addItem(
          `${index + 1}. ${core.stepLabel(step)}`,
          { kind: "step", index },
          "feed-editor-step-item"
        );
        item.append(node("span", "feed-editor-step-summary", core.stepSummary(step)));
      });
      const addDetails = document.createElement("details");
      addDetails.className = "feed-editor-add";
      const summary = document.createElement("summary");
      summary.textContent = "+ Add step";
      addDetails.append(summary);
      const groups = new Map();
      for (const step of this.schema.steps) {
        if (!groups.has(step.group)) groups.set(step.group, []);
        groups.get(step.group).push(step);
      }
      for (const [group, steps] of groups) {
        addDetails.append(node("p", "small muted", this.groupLabel(group)));
        const wrap = node("div", "feed-editor-add-grid");
        for (const step of steps) {
          const add = button(step.label, "feed-editor-add-button");
          add.title = step.description;
          add.addEventListener("click", () => this.addStep(step.id));
          wrap.append(add);
        }
        addDetails.append(wrap);
      }
      this.outline.append(addDetails);

      addSection("Pipeline");
      addItem("Pagination", { kind: "pagination" });
      addItem("Backfill", { kind: "backfill" });
      addItem("Limits", { kind: "limits" });
      addItem("Output", { kind: "output" });
    }

    groupLabel(group) {
      return this.schema.step_groups?.find((entry) => entry.value === group)?.label || group;
    }

    select(selection) {
      this.selection = selection;
      this.renderOutline();
      this.renderInspector();
      if (this.inspector) this.inspector.scrollTop = 0;
    }

    renderInspector() {
      if (!this.inspector) return;
      this.inspector.replaceChildren();
      if (this.pendingDraft) this.inspector.append(this.renderDraftBanner());
      switch (this.selection.kind) {
        case "basics":
          this.inspector.append(this.basicsInspector());
          break;
        case "pagination":
          this.inspector.append(this.paginationInspector("pagination"));
          break;
        case "backfill":
          this.inspector.append(this.backfillInspector());
          break;
        case "limits":
          this.inspector.append(this.limitsInspector());
          break;
        case "output":
          this.inspector.append(this.outputInspector());
          break;
        case "step":
          this.inspector.append(this.stepInspector(this.pipeline.steps[this.selection.index], {
            index: this.selection.index,
            seen: core.seenStepIds(this.pipeline.steps, this.selection.index),
            topLevel: true,
          }));
          break;
        case "branchStep":
          this.inspector.append(this.branchStepInspector(this.selection));
          break;
        default:
          this.inspector.append(this.basicsInspector());
      }
    }

    renderDraftBanner() {
      const banner = node("div", "feed-editor-draft");
      const date = this.pendingDraft?.saved_at
        ? new Date(this.pendingDraft.saved_at).toLocaleString()
        : "earlier";
      banner.append(
        node("p", "feed-editor-draft-text", `An unsaved draft from ${date} is available.`)
      );
      const actions = node("div", "row");
      const restore = button("Restore draft", "button small");
      restore.addEventListener("click", () => this.restoreDraft());
      const discard = button("Discard draft");
      discard.addEventListener("click", () => this.discardDraft());
      actions.append(restore, discard);
      banner.append(actions);
      return banner;
    }

    page(title, description) {
      const wrapper = node("section", "feed-editor-page");
      const head = node("header", "feed-editor-page-head");
      head.append(node("h3", "", title));
      if (description) head.append(node("p", "small muted", description));
      wrapper.append(head);
      return wrapper;
    }

    basicsInspector() {
      const wrapper = this.page(
        "Source",
        "These fields describe the source. The pipeline below is authoritative."
      );
      const grid = node("div", "feed-editor-grid");
      grid.append(
        this.basicField("Name", "text", this.meta.name, (value) => {
          this.meta.name = value;
          this.markDirty({ outline: false });
          $("feed-editor-title").textContent = value || (this.source ? this.source.name : "Add source");
        }, { placeholder: "A short label" })
      );
      grid.append(
        this.basicField("Labels", "text", (this.meta.labels || []).join(", "), (value) => {
          this.meta.labels = value
            .split(",")
            .map((label) => label.trim())
            .filter(Boolean);
          this.markDirty({ outline: false });
        }, { placeholder: "ai, rust, news" })
      );
      grid.append(
        this.basicField("Refresh interval (minutes)", "number", this.meta.intervalMinutes, (value) => {
          this.meta.intervalMinutes = Math.max(1, Number(value) || 1);
          this.markDirty({ outline: false });
        }, { min: 1, max: 10080 })
      );
      grid.append(
        this.basicField("Retention override (days)", "number", this.meta.retentionDays, (value) => {
          this.meta.retentionDays = value;
          this.markDirty({ outline: false });
        }, { min: 1, max: 3650, placeholder: "Use module default" })
      );
      const folder = node("label", "field");
      folder.append(node("span", "", "Folder"));
      const select = document.createElement("select");
      select.append(option("", "Top level"));
      const context = this.options.getContext?.() || {};
      for (const entry of context.folders || []) {
        select.append(option(entry.id, entry.name));
      }
      select.value = this.meta.folderId || "";
      select.addEventListener("change", () => {
        this.meta.folderId = select.value;
        this.markDirty({ outline: false });
      });
      folder.append(select);
      grid.append(folder);

      const connection = node("label", "field");
      connection.append(node("span", "", "Connection"));
      const connectionSelect = document.createElement("select");
      connectionSelect.append(option("", "None"));
      for (const credential of this.credentialOptions()) {
        connectionSelect.append(option(credential.id, this.credentialLabel(credential)));
      }
      connectionSelect.value = this.credentialId || "";
      connectionSelect.addEventListener("change", () => {
        this.credentialId = connectionSelect.value;
        this.markDirty({ outline: false });
      });
      connection.append(connectionSelect);
      connection.append(
        node(
          "small",
          "muted",
          "Used by auth steps that do not name their own connection. Secrets stay in the local database."
        )
      );
      grid.append(connection);

      const checks = node("div", "feed-editor-checks");
      checks.append(
        this.basicCheck("Refresh automatically", this.meta.enabled, (checked) => {
          this.meta.enabled = checked;
          this.markDirty({ outline: false });
        })
      );
      checks.append(
        this.basicCheck("Hidden source", this.meta.hidden, (checked) => {
          this.meta.hidden = checked;
          this.markDirty({ outline: false });
        })
      );
      wrapper.append(grid, checks);
      wrapper.append(
        node(
          "p",
          "small muted",
          this.template
            ? `Started from the “${this.example(this.template)?.label || this.template}” example. Editing any pipeline field makes this source custom.`
            : "Custom pipeline. Start from an example at any time; the current draft is replaced only after confirmation."
        )
      );
      const summary = node("div", "feed-editor-summary");
      summary.append(
        this.summaryRow("Steps", String(this.pipeline.steps.length)),
        this.summaryRow(
          "Backfill",
          this.pipeline.backfill?.type && this.pipeline.backfill.type !== "none" ? "Yes" : "No"
        ),
        this.summaryRow("Content mode", this.pipeline.output?.content_mode || "article")
      );
      wrapper.append(summary);
      return wrapper;
    }

    summaryRow(label, value) {
      const row = node("div", "feed-editor-summary-row");
      row.append(node("span", "muted", label), node("strong", "", value));
      return row;
    }

    credentialOptions() {
      const context = this.options.getContext?.() || {};
      return Array.isArray(context.credentials) ? context.credentials : [];
    }

    credentialLabel(credential) {
      const kind =
        (this.schema?.credential_kinds || []).find((entry) => entry.value === credential.kind)?.label ||
        credential.kind ||
        "Connection";
      return `${credential.name} · ${kind}`;
    }

    credentialControl(value, onChange) {
      const element = document.createElement("select");
      element.append(option("", "Use source connection"));
      const credentials = this.credentialOptions();
      for (const credential of credentials) {
        element.append(option(credential.id, this.credentialLabel(credential)));
      }
      element.value = value || "";
      if (![...element.options].some((entry) => entry.value === element.value)) {
        element.prepend(option(element.value, element.value));
      }
      element.addEventListener("change", () => {
        onChange(element.value || undefined);
      });
      const wrap = node("div", "feed-editor-credential");
      wrap.append(element);
      if (!credentials.length) {
        wrap.append(
          node(
            "p",
            "small muted",
            "No connections saved yet. Add one in Sources and data → Connections."
          )
        );
      }
      return wrap;
    }

    basicField(labelText, type, value, onChange, { placeholder = "", min, max } = {}) {
      const label = node("label", "field");
      label.append(node("span", "", labelText));
      const field = input(type);
      field.value = value ?? "";
      if (placeholder) field.placeholder = placeholder;
      if (min !== undefined) field.min = String(min);
      if (max !== undefined) field.max = String(max);
      field.addEventListener("input", () => onChange(field.value));
      label.append(field);
      return label;
    }

    basicCheck(labelText, checked, onChange) {
      const label = node("label", "feed-check");
      const box = input("checkbox");
      box.checked = Boolean(checked);
      box.addEventListener("change", () => onChange(box.checked));
      label.append(box, node("span", "", labelText));
      return label;
    }

    stepForSelection(selection) {
      if (selection.kind === "step") {
        return {
          step: this.pipeline.steps[selection.index],
          seen: core.seenStepIds(this.pipeline.steps, selection.index),
          topLevel: true,
        };
      }
      if (selection.kind === "branchStep") {
        const fallback = this.pipeline.steps[selection.fallbackIndex];
        const branch = fallback?.branches?.[selection.branchIndex];
        const step = branch?.steps?.[selection.stepIndex];
        const seen = [
          ...core.seenStepIds(this.pipeline.steps, selection.fallbackIndex),
          ...core.seenStepIds(branch?.steps || [], selection.stepIndex),
        ];
        return { step, seen, topLevel: false };
      }
      return null;
    }

    stepInspector(step, { index, seen, topLevel }) {
      if (!step) return this.page("Step", "This step no longer exists.");
      const meta = this.schema.steps.find((entry) => entry.id === step.type);
      const wrapper = this.page(
        meta?.label || core.stepLabel(step),
        meta?.description || "Configure this pipeline step."
      );
      const head = node("div", "feed-editor-step-head");
      const idLabel = node("label", "field feed-editor-step-id");
      idLabel.append(node("span", "", "Step id"));
      const idInput = input("text");
      idInput.value = step.id || "";
      idInput.className = "mono";
      idInput.maxLength = 64;
      idInput.addEventListener("change", () => this.renameStep(step, idInput));
      idLabel.append(idInput);
      head.append(idLabel);

      const actions = node("div", "row feed-editor-step-actions");
      if (topLevel) {
        const up = button("↑", "icon-button");
        up.title = "Move step up";
        up.disabled = index === 0;
        up.addEventListener("click", () => this.moveStep(index, -1));
        const down = button("↓", "icon-button");
        down.title = "Move step down";
        down.disabled = index >= this.pipeline.steps.length - 1;
        down.addEventListener("click", () => this.moveStep(index, 1));
        actions.append(up, down);
      }
      const duplicate = button("Duplicate");
      duplicate.addEventListener("click", () => this.duplicateStep(step, { index, topLevel }));
      const remove = button("Delete", "button ghost small is-danger");
      remove.addEventListener("click", () => this.deleteStep(step, { index, topLevel }));
      actions.append(duplicate, remove);
      head.append(actions);
      wrapper.append(head);

      if (topLevel && !core.FINAL_STEP_TYPES.has(step.type) && index === this.pipeline.steps.length - 1) {
        wrapper.append(
          node(
            "p",
            "feed-editor-warning",
            "This is the last step. Pipelines must end in Map items, Feed read, Fallback, or Sample."
          )
        );
      }

      const form = node("div", "feed-editor-form");
      for (const field of meta?.fields || []) {
        if (field.key === "id") continue;
        form.append(
          this.renderField(field, step[field.key], (value, options = {}) => {
            this.setStepField(step, field.key, value, options);
            this.markDirty();
            if (options.rerender) {
              this.renderInspector();
              this.scheduleValidation();
            }
          }, { step, seen, rerender: () => this.renderInspector() })
        );
      }
      wrapper.append(form);
      return wrapper;
    }

    branchStepInspector(selection) {
      const resolved = this.stepForSelection(selection);
      if (!resolved?.step) {
        return this.page("Branch step", "This branch step no longer exists.");
      }
      const fallback = this.pipeline.steps[selection.fallbackIndex];
      const wrapper = this.stepInspector(resolved.step, {
        index: selection.stepIndex,
        seen: resolved.seen,
        topLevel: false,
      });
      const back = button(`← Back to ${fallback?.id || "fallback"}`, "button ghost small");
      back.addEventListener("click", () =>
        this.select({ kind: "step", index: selection.fallbackIndex })
      );
      wrapper.prepend(back);
      return wrapper;
    }

    renameStep(step, field) {
      const next = core.slugify(field.value);
      const oldId = step.id;
      if (!next) {
        field.value = oldId;
        this.setStatus("Step ids cannot be empty.", "bad");
        return;
      }
      if (next === oldId) {
        field.value = next;
        return;
      }
      if (this.collectIds().some((id) => id === next && id !== oldId)) {
        field.value = oldId;
        this.setStatus(`The id “${next}” is already used.`, "bad");
        return;
      }
      step.id = next;
      const updated = core.renameStepReferences(this.pipeline, oldId, next);
      this.markDirty();
      this.render();
      this.scheduleValidation();
      this.setStatus(
        updated ? `Renamed step and updated ${updated} reference(s).` : "Step renamed.",
        "good"
      );
    }

    setStepField(step, key, value, { keepEmpty = false } = {}) {
      if (value === undefined || value === null) {
        delete step[key];
        return;
      }
      if (value === "" && !keepEmpty) {
        delete step[key];
        return;
      }
      if (Array.isArray(value) && value.length === 0 && !keepEmpty) {
        delete step[key];
        return;
      }
      step[key] = value;
    }

    moveStep(index, delta) {
      const next = index + delta;
      if (next < 0 || next >= this.pipeline.steps.length) return;
      const [step] = this.pipeline.steps.splice(index, 1);
      this.pipeline.steps.splice(next, 0, step);
      this.selection = { kind: "step", index: next };
      this.markDirty();
      this.render();
      this.scheduleValidation();
    }

    duplicateStep(step, { index, topLevel }) {
      const copy = core.deepClone(step);
      const taken = this.collectIds();
      copy.id = core.uniqueId(`${step.id || step.type}-copy`, taken);
      if (topLevel) {
        this.pipeline.steps.splice(index + 1, 0, copy);
        this.selection = { kind: "step", index: index + 1 };
      } else if (this.selection.kind === "branchStep") {
        const fallback = this.pipeline.steps[this.selection.fallbackIndex];
        const branch = fallback?.branches?.[this.selection.branchIndex];
        if (!branch) return;
        branch.steps.splice(this.selection.stepIndex + 1, 0, copy);
        this.selection = {
          ...this.selection,
          stepIndex: this.selection.stepIndex + 1,
        };
      }
      this.markDirty();
      this.render();
      this.scheduleValidation();
    }

    deleteStep(step, { index, topLevel }) {
      if (topLevel) {
        this.pipeline.steps.splice(index, 1);
        this.selection = { kind: "basics" };
      } else if (this.selection.kind === "branchStep") {
        const fallback = this.pipeline.steps[this.selection.fallbackIndex];
        const branch = fallback?.branches?.[this.selection.branchIndex];
        if (!branch) return;
        branch.steps.splice(this.selection.stepIndex, 1);
        this.selection = { kind: "step", index: this.selection.fallbackIndex };
      }
      const cleared = core.clearStepReferences(this.pipeline, step.id);
      this.markDirty();
      this.render();
      this.scheduleValidation();
      this.setStatus(
        cleared
          ? `Step removed and ${cleared} reference(s) cleared.`
          : "Step removed.",
        "good"
      );
    }

    collectIds() {
      const ids = [];
      const walk = (steps) => {
        for (const step of steps || []) {
          ids.push(step.id);
          if (step.type === "fallback") {
            for (const branch of step.branches || []) walk(branch.steps);
          }
        }
      };
      walk(this.pipeline.steps);
      return ids;
    }

    addStep(type) {
      const meta = this.schema.steps.find((entry) => entry.id === type);
      if (!meta) return;
      const seen = core.seenStepIds(this.pipeline.steps, this.pipeline.steps.length);
      const from = seen[seen.length - 1] || "";
      const id = core.uniqueId(type === "http" ? "page" : type, this.collectIds());
      const step = core.defaultStep(type, id, from);
      this.pipeline.steps.push(step);
      this.selection = { kind: "step", index: this.pipeline.steps.length - 1 };
      this.markDirty();
      this.render();
      this.scheduleValidation();
      this.setStatus(`${meta.label} added.`, "good");
    }

    renderField(field, value, onChange, context = {}) {
      const wrapper =
        ["mapping", "condition_list", "branch_list", "json_tree", "key_value", "auth", "media_filter", "language_detect", "extract"].includes(
          field.kind
        )
          ? node("section", "feed-editor-field-block")
          : node("label", "field");
      const head = node("div", "feed-editor-field-head");
      const label = node("span", "feed-editor-field-label", field.label);
      if (field.required) label.append(node("span", "feed-editor-required", " *"));
      head.append(label);
      if (field.help) head.append(node("p", "small muted", field.help));
      wrapper.append(head);

      const body = node("div", "feed-editor-field-body");
      wrapper.append(body);
      const error = this.fieldError(field.key, context.step);
      if (error) wrapper.append(node("p", "small feed-editor-field-error", error));

      const control = (value, nextValue, options) => {
        onChange(nextValue, options);
      };

      switch (field.kind) {
        case "boolean":
          body.append(
            this.booleanControl(value, field, (next) => control(value, next))
          );
          break;
        case "select":
          body.append(
            this.selectControl(field, value, (next) =>
              control(value, next, { rerender: this.structuralKey(field.key) })
            )
          );
          break;
        case "multiselect":
          body.append(
            this.multiselectControl(field, value, (next) => control(value, next))
          );
          break;
        case "string_list":
          body.append(this.stringListControl(value, (next) => control(value, next), field));
          break;
        case "number":
          body.append(this.numberControl(field, value, (next) => control(value, next)));
          break;
        case "textarea":
          body.append(this.textControl(field, value, "textarea", (next) => control(value, next)));
          break;
        case "path":
        case "template":
        case "regex":
          body.append(this.textControl(field, value, "text", (next) => control(value, next), context));
          break;
        case "date":
          body.append(this.textControl(field, value, "date", (next) => control(value, next)));
          break;
        case "credential":
          body.append(
            this.credentialControl(value, (next) => control(value, next))
          );
          break;
        case "step_reference":
          body.append(
            this.stepReferenceControl(field, value, context.seen || [], (next) =>
              control(value, next)
            )
          );
          break;
        case "step_reference_list":
          body.append(
            this.stepReferenceListControl(field, value, context.seen || [], (next) =>
              control(value, next)
            )
          );
          break;
        case "json_tree":
        case "key_value":
          body.append(this.jsonTreeControl(value, (next) => control(value, next), context));
          break;
        case "condition_list":
          body.append(
            this.conditionListControl(value, (next) => control(value, next), context)
          );
          break;
        case "mapping":
          body.append(
            this.mappingControl(value, (next) => control(value, next), context)
          );
          break;
        case "media_filter":
          body.append(
            this.mediaFilterControl(value, (next) => control(value, next), context)
          );
          break;
        case "language_detect":
          body.append(
            this.languageDetectControl(value, (next) => control(value, next), context)
          );
          break;
        case "auth":
          body.append(this.authControl(value, (next) => control(value, next), context));
          break;
        case "branch_list":
          body.append(this.branchListControl(value, (next) => control(value, next), field));
          break;
        case "extract":
          body.append(
            this.extractControl(field, value, (next) => control(value, next, { rerender: true }))
          );
          break;
        default:
          body.append(this.textControl(field, value, "text", (next) => control(value, next)));
      }
      return wrapper;
    }

    structuralKey(key) {
      return ["method", "parse", "inject", "direction", "compare", "update", "content_format", "mode"].includes(
        key
      );
    }

    fieldError(key, step) {
      const type = step?.type;
      return (
        this.errors.find((error) => {
          if (!error.path) return false;
          if (error.path === key) return true;
          if (type && error.path === `${type}.${key}`) return true;
          if (error.path.endsWith(`.${key}`)) return true;
          return false;
        })?.message || ""
      );
    }

    textControl(field, value, type, onChange, context = {}) {
      const element = type === "textarea" ? node("textarea") : input(type);
      if (type === "textarea") element.rows = 3;
      if (field.kind === "path" || field.kind === "template" || field.kind === "regex") {
        element.className = "mono";
      }
      element.value = value ?? "";
      if (field.placeholder) element.placeholder = field.placeholder;
      if (field.minimum !== undefined) element.min = String(field.minimum);
      if (field.maximum !== undefined) element.max = String(field.maximum);
      if (field.kind === "path" || field.kind === "template") {
        const listId = `feed-editor-paths-${++this.uid}`;
        const list = document.createElement("datalist");
        list.id = listId;
        for (const suggestion of this.pathSuggestions()) {
          list.append(option(suggestion, suggestion));
        }
        element.setAttribute("list", listId);
        element.addEventListener("focus", () => {
          this.lastPath = { input: element, template: field.kind === "template" };
        });
        element.insertAdjacentElement("afterend", list);
        if (this.tracePaths.length) {
          const picker = document.createElement("select");
          picker.className = "feed-editor-path-picker";
          picker.append(option("", "Insert a path from the last trace…"));
          for (const path of this.tracePaths) picker.append(option(path, path));
          picker.addEventListener("change", () => {
            if (!picker.value) return;
            this.insertPathInto(element, picker.value, field.kind === "template");
            picker.value = "";
          });
          element.insertAdjacentElement("afterend", picker);
        }
      }
      if (field.kind === "template") {
        element.placeholder = element.placeholder || "https://example.com/{path}";
      }
      element.addEventListener("input", () => onChange(element.value));
      return element;
    }

    numberControl(field, value, onChange) {
      const element = input("number");
      element.value = value ?? "";
      if (field.placeholder) element.placeholder = field.placeholder;
      if (field.minimum !== undefined) element.min = String(field.minimum);
      if (field.maximum !== undefined) element.max = String(field.maximum);
      element.addEventListener("input", () => {
        if (element.value === "") onChange(undefined);
        else {
          const number = Number(element.value);
          onChange(Number.isFinite(number) ? number : undefined);
        }
      });
      return element;
    }

    booleanControl(value, field, onChange) {
      const label = node("label", "feed-check");
      const box = input("checkbox");
      box.checked = Boolean(value);
      box.addEventListener("change", () => onChange(box.checked));
      label.append(box, node("span", "", field.placeholder || "Enabled"));
      return label;
    }

    selectControl(field, value, onChange) {
      const element = document.createElement("select");
      const options = [...(field.options || [])];
      if (!field.required && !options.some((entry) => entry.value === "")) {
        element.append(option("", "None"));
      }
      for (const entry of options) element.append(option(entry.value, entry.label));
      element.value = value ?? (field.default !== undefined ? field.default : "");
      if (![...element.options].some((entry) => entry.value === element.value)) {
        element.prepend(option(element.value, element.value));
      }
      element.addEventListener("change", () => {
        const next = element.value;
        onChange(next === "" ? undefined : next);
      });
      return element;
    }

    multiselectControl(field, value, onChange) {
      const wrap = node("div", "feed-editor-checks");
      const selected = new Set(Array.isArray(value) ? value : []);
      for (const entry of field.options || []) {
        const label = node("label", "feed-check");
        const box = input("checkbox");
        box.value = entry.value;
        box.checked = selected.has(entry.value);
        box.addEventListener("change", () => {
          if (box.checked) selected.add(entry.value);
          else selected.delete(entry.value);
          onChange([...selected]);
        });
        label.append(box, node("span", "", entry.label));
        wrap.append(label);
      }
      return wrap;
    }

    stringListControl(value, onChange, field) {
      const list = Array.isArray(value) ? [...value] : [];
      const wrap = node("div", "feed-editor-list");
      const rows = node("div", "feed-editor-list-rows");
      const renderRows = () => {
        rows.replaceChildren();
        list.forEach((entry, index) => {
          const row = node("div", "feed-editor-list-row");
          const text = input("text");
          text.value = entry;
          text.addEventListener("input", () => {
            list[index] = text.value;
            onChange([...list]);
          });
          const up = button("↑", "icon-button");
          up.disabled = index === 0;
          up.addEventListener("click", () => {
            [list[index - 1], list[index]] = [list[index], list[index - 1]];
            onChange([...list]);
            renderRows();
          });
          const down = button("↓", "icon-button");
          down.disabled = index === list.length - 1;
          down.addEventListener("click", () => {
            [list[index + 1], list[index]] = [list[index], list[index + 1]];
            onChange([...list]);
            renderRows();
          });
          const remove = button("×", "icon-button");
          remove.addEventListener("click", () => {
            list.splice(index, 1);
            onChange(list.length ? [...list] : undefined);
            renderRows();
          });
          row.append(text, up, down, remove);
          rows.append(row);
        });
      };
      renderRows();
      const add = node("div", "feed-editor-list-add");
      const entry = input("text");
      entry.placeholder = field.placeholder || "Add value";
      const addButton = button(field.add_label || "Add");
      const commit = () => {
        const text = entry.value.trim();
        if (!text) return;
        list.push(text);
        entry.value = "";
        onChange([...list]);
        renderRows();
      };
      addButton.addEventListener("click", commit);
      entry.addEventListener("keydown", (event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          commit();
        }
      });
      add.append(entry, addButton);
      wrap.append(rows, add);
      return wrap;
    }

    stepReferenceControl(field, value, seen, onChange) {
      const listId = `feed-editor-steps-${++this.uid}`;
      const element = input("text");
      element.className = "mono";
      element.value = value ?? "";
      element.placeholder = field.placeholder || seen[seen.length - 1] || "step-id";
      const list = document.createElement("datalist");
      list.id = listId;
      for (const id of seen) {
        const entry = option(id, id);
        entry.label = `${id} · earlier step`;
        list.append(entry);
      }
      for (const variable of this.variables()) list.append(option(variable.value, variable.label));
      element.setAttribute("list", listId);
      element.addEventListener("focus", () => {
        this.lastPath = { input: element, template: false };
      });
      element.addEventListener("input", () => onChange(element.value));
      element.insertAdjacentElement("afterend", list);
      return element;
    }

    stepReferenceListControl(field, value, seen, onChange) {
      const selected = new Set(Array.isArray(value) ? value : []);
      const wrap = node("div", "feed-editor-checks");
      if (!seen.length) {
        wrap.append(node("p", "small muted", "Add an earlier step first."));
        return wrap;
      }
      for (const id of seen) {
        const label = node("label", "feed-check");
        const box = input("checkbox");
        box.checked = selected.has(id);
        box.addEventListener("change", () => {
          if (box.checked) selected.add(id);
          else selected.delete(id);
          onChange(selected.size ? [...selected] : undefined);
        });
        label.append(box, node("span", "mono", id));
        wrap.append(label);
      }
      return wrap;
    }

    variables() {
      return this.schema?.variables || [];
    }

    pathSuggestions() {
      const values = new Set(this.variables().map((entry) => entry.value));
      for (const path of this.tracePaths) values.add(path);
      return [...values];
    }

    insertPathInto(element, path, template) {
      if (!element) return;
      const insertion = template ? `{${path}}` : path;
      const start = element.selectionStart ?? element.value.length;
      const end = element.selectionEnd ?? element.value.length;
      element.value = `${element.value.slice(0, start)}${insertion}${element.value.slice(end)}`;
      const cursor = start + insertion.length;
      element.setSelectionRange?.(cursor, cursor);
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.focus();
    }

    jsonTreeControl(value, onChange, context) {
      const root = this.jsonNode(value, onChange, context, 0);
      return root;
    }

    jsonNode(value, onChange, context, depth) {
      let current = value === undefined ? null : value;
      const type = core.jsonType(current);
      const wrap = node("div", `feed-editor-json-node depth-${Math.min(depth, 3)}`);
      const commit = (next) => {
        current = next;
        onChange(next);
      };
      const head = node("div", "feed-editor-json-head");
      const typeSelect = document.createElement("select");
      typeSelect.className = "feed-editor-json-type";
      for (const [id, label] of [
        ["string", "Text"],
        ["number", "Number"],
        ["boolean", "Boolean"],
        ["null", "Null"],
        ["object", "Object"],
        ["array", "Array"],
      ]) {
        typeSelect.append(option(id, label));
      }
      typeSelect.value = type === "undefined" ? "null" : type;
      typeSelect.addEventListener("change", () => {
        commit(core.convertJsonValue(current, typeSelect.value));
        context.rerender?.();
      });
      head.append(typeSelect);
      if (type === "object") {
        const add = button("+ key");
        add.addEventListener("click", () => {
          const next = { ...(current || {}) };
          next[`key${Object.keys(next).length + 1}`] = "";
          commit(next);
          context.rerender?.();
        });
        head.append(add);
      } else if (type === "array") {
        const add = button("+ item");
        add.addEventListener("click", () => {
          commit([...(current || []), ""]);
          context.rerender?.();
        });
        head.append(add);
      }
      wrap.append(head);

      if (type === "object") {
        const rows = node("div", "feed-editor-json-rows");
        for (const [key, child] of Object.entries(current || {})) {
          const row = node("div", "feed-editor-json-row");
          const keyInput = input("text");
          keyInput.value = key;
          keyInput.className = "mono feed-editor-json-key";
          keyInput.addEventListener("change", () => {
            if (keyInput.value === key) return;
            const next = {};
            for (const [entryKey, entryValue] of Object.entries(current || {})) {
              next[entryKey === key ? keyInput.value : entryKey] = entryValue;
            }
            commit(next);
            context.rerender?.();
          });
          const remove = button("×", "icon-button");
          remove.addEventListener("click", () => {
            const next = { ...(current || {}) };
            delete next[key];
            commit(next);
            context.rerender?.();
          });
          row.append(
            keyInput,
            this.jsonNode(
              child,
              (next) => commit({ ...(current || {}), [key]: next }),
              context,
              depth + 1
            ),
            remove
          );
          rows.append(row);
        }
        wrap.append(rows);
      } else if (type === "array") {
        const rows = node("div", "feed-editor-json-rows");
        (current || []).forEach((child, index) => {
          const row = node("div", "feed-editor-json-row");
          row.append(node("span", "feed-editor-json-index mono", String(index)));
          row.append(
            this.jsonNode(
              child,
              (next) => {
                const copy = [...(current || [])];
                copy[index] = next;
                commit(copy);
              },
              context,
              depth + 1
            )
          );
          const up = button("↑", "icon-button");
          up.disabled = index === 0;
          up.addEventListener("click", () => {
            const copy = [...(current || [])];
            [copy[index - 1], copy[index]] = [copy[index], copy[index - 1]];
            commit(copy);
            context.rerender?.();
          });
          const down = button("↓", "icon-button");
          down.disabled = index === current.length - 1;
          down.addEventListener("click", () => {
            const copy = [...(current || [])];
            [copy[index + 1], copy[index]] = [copy[index], copy[index + 1]];
            commit(copy);
            context.rerender?.();
          });
          const remove = button("×", "icon-button");
          remove.addEventListener("click", () => {
            const copy = [...(current || [])];
            copy.splice(index, 1);
            commit(copy);
            context.rerender?.();
          });
          row.append(up, down, remove);
          rows.append(row);
        });
        wrap.append(rows);
      } else if (type === "boolean") {
        const check = input("checkbox");
        check.checked = Boolean(current);
        check.addEventListener("change", () => commit(check.checked));
        wrap.append(check);
      } else if (type === "null") {
        wrap.append(node("p", "small muted", "Null value"));
      } else if (type === "number") {
        const number = input("number");
        number.value = current ?? 0;
        number.addEventListener("input", () => commit(Number(number.value)));
        wrap.append(number);
      } else {
        const text = input("text");
        text.value = current ?? "";
        text.className = "mono";
        text.addEventListener("input", () => commit(text.value));
        wrap.append(text);
      }
      return wrap;
    }

    conditionListControl(value, onChange, context) {
      const conditions = Array.isArray(value) ? [...value] : [];
      const wrap = node("div", "feed-editor-conditions");
      const render = () => {
        wrap.replaceChildren();
        conditions.forEach((condition, index) => {
          wrap.append(this.conditionRow(condition, index, conditions, onChange, context, render));
        });
        if (!conditions.length) {
          wrap.append(node("p", "small muted", "No conditions yet."));
        }
        const add = button("Add condition");
        add.addEventListener("click", () => {
          conditions.push(core.defaultCondition());
          onChange([...conditions]);
          render();
        });
        wrap.append(add);
      };
      render();
      return wrap;
    }

    conditionRow(condition, index, conditions, onChange, context, rerender) {
      const row = node("div", "feed-editor-condition-row");
      const path = input("text");
      path.value = condition.path || "";
      path.className = "mono";
      path.placeholder = "path";
      path.addEventListener("focus", () => {
        this.lastPath = { input: path, template: false };
      });
      path.addEventListener("input", () => {
        condition.path = path.value;
        onChange([...conditions]);
      });

      const operator = document.createElement("select");
      for (const entry of this.schema.conditions.operators) {
        operator.append(option(entry.value, entry.label));
      }
      operator.value = condition.op || "exists";
      operator.addEventListener("change", () => {
        condition.op = operator.value;
        const kind = core.operatorValueKind(condition.op);
        condition.value = kind === "string_list" ? [] : kind === "none" ? null : "";
        onChange([...conditions]);
        rerender();
      });

      const valueWrap = node("div", "feed-editor-condition-value");
      const kind = core.operatorValueKind(condition.op);
      if (kind === "none") {
        valueWrap.append(node("span", "small muted", "No value"));
      } else if (kind === "string_list") {
        const area = node("textarea");
        area.rows = 2;
        area.value = core.conditionValueText(condition);
        area.placeholder = "One value per line";
        area.addEventListener("input", () => {
          condition.value = core.conditionValueFromEditor("in", area.value);
          onChange([...conditions]);
        });
        valueWrap.append(area);
      } else if (kind === "number") {
        const number = input("number");
        number.value = condition.value ?? "";
        number.addEventListener("input", () => {
          condition.value = Number(number.value);
          onChange([...conditions]);
        });
        valueWrap.append(number);
      } else if (kind === "regex") {
        const text = input("text");
        text.className = "mono";
        text.value = condition.value ?? "";
        text.placeholder = "^pattern$";
        text.addEventListener("input", () => {
          condition.value = text.value;
          onChange([...conditions]);
        });
        valueWrap.append(text);
      } else {
        const type = document.createElement("select");
        for (const [id, label] of [
          ["string", "Text"],
          ["number", "Number"],
          ["boolean", "Boolean"],
          ["null", "Null"],
        ]) {
          type.append(option(id, label));
        }
        const currentType = core.conditionValueType(condition);
        type.value = ["array", "object"].includes(currentType) ? "string" : currentType;
        const valueInput = input("text");
        valueInput.value = core.conditionValueText(condition);
        valueInput.addEventListener("input", () => {
          condition.value = core.conditionValueFromEditor(
            condition.op,
            valueInput.value,
            type.value
          );
          onChange([...conditions]);
        });
        type.addEventListener("change", () => {
          condition.value = core.conditionValueFromEditor(
            condition.op,
            condition.value,
            type.value
          );
          onChange([...conditions]);
          rerender();
        });
        valueWrap.append(type, valueInput);
      }
      row.append(path, operator, valueWrap);

      const caseLabel = node("label", "feed-check feed-editor-case");
      const caseBox = input("checkbox");
      caseBox.checked = Boolean(condition.case_insensitive);
      caseBox.addEventListener("change", () => {
        condition.case_insensitive = caseBox.checked;
        onChange([...conditions]);
      });
      caseLabel.append(caseBox, node("span", "", "Aa"));
      row.append(caseLabel);

      const actions = node("div", "row feed-editor-row-actions");
      const up = button("↑", "icon-button");
      up.disabled = index === 0;
      up.addEventListener("click", () => {
        [conditions[index - 1], conditions[index]] = [conditions[index], conditions[index - 1]];
        onChange([...conditions]);
        rerender();
      });
      const down = button("↓", "icon-button");
      down.disabled = index === conditions.length - 1;
      down.addEventListener("click", () => {
        [conditions[index + 1], conditions[index]] = [conditions[index], conditions[index + 1]];
        onChange([...conditions]);
        rerender();
      });
      const duplicate = button("Duplicate");
      duplicate.addEventListener("click", () => {
        conditions.splice(index + 1, 0, core.deepClone(condition));
        onChange([...conditions]);
        rerender();
      });
      const remove = button("×", "icon-button");
      remove.addEventListener("click", () => {
        conditions.splice(index, 1);
        onChange([...conditions]);
        rerender();
      });
      actions.append(up, down, duplicate, remove);
      row.append(actions);
      return row;
    }

    mappingControl(value, onChange, context) {
      const mapping = value && typeof value === "object" ? { ...value } : {};
      const wrap = node("div", "feed-editor-mapping");
      for (const section of this.schema.mapping_sections) {
        const fieldset = document.createElement("fieldset");
        fieldset.className = "feed-editor-mapping-section";
        const legend = document.createElement("legend");
        legend.textContent = section.label;
        fieldset.append(legend);
        if (section.help) fieldset.append(node("p", "small muted", section.help));
        const grid = node("div", "feed-editor-grid");
        for (const field of section.fields) {
          grid.append(
            this.renderField(field, mapping[field.key], (next, options = {}) => {
              if (next === undefined || next === "") delete mapping[field.key];
              else if (Array.isArray(next) && !next.length) delete mapping[field.key];
              else mapping[field.key] = next;
              onChange({ ...mapping });
              if (options.rerender) this.renderInspector();
            }, context)
          );
        }
        fieldset.append(grid);
        wrap.append(fieldset);
      }
      return wrap;
    }

    mediaFilterControl(value, onChange, context) {
      const wrap = node("div", "feed-editor-optional");
      if (!value || typeof value !== "object") {
        const add = button("Add media filter");
        add.addEventListener("click", () => {
          onChange({
            max_items: 8,
            where: [],
            mode: "all",
            sensitive: false,
            sensitive_where: [],
            sensitive_mode: "all",
          });
          this.renderInspector();
        });
        wrap.append(
          node("p", "small muted", "No media filter. All media entries are kept."),
          add
        );
        return wrap;
      }
      const filter = { ...value };
      const grid = node("div", "feed-editor-grid");
      grid.append(
        this.localNumber("Maximum items", filter.max_items ?? 8, (next) => {
          filter.max_items = next;
          onChange({ ...filter });
        }, 1, 8)
      );
      grid.append(
        this.localSelect(
          "Match mode",
          filter.mode || "all",
          [
            ["all", "All conditions"],
            ["any", "Any condition"],
          ],
          (next) => {
            filter.mode = next;
            onChange({ ...filter });
          }
        )
      );
      wrap.append(grid);
      const conditions = node("div", "feed-editor-field-block");
      conditions.append(
        this.renderField(
          {
            key: "where",
            label: "Keep media where",
            kind: "condition_list",
            options: [],
            help: "Conditions are evaluated against each media entry.",
          },
          filter.where || [],
          (next) => {
            filter.where = next || [];
            onChange({ ...filter });
          },
          context
        )
      );
      wrap.append(conditions);
      wrap.append(
        this.basicCheck("Mark the item sensitive when media matches", filter.sensitive, (checked) => {
          filter.sensitive = checked;
          onChange({ ...filter });
          this.renderInspector();
        })
      );
      if (filter.sensitive) {
        wrap.append(
          this.renderField(
            {
              key: "sensitive_where",
              label: "Sensitive when",
              kind: "condition_list",
              options: [],
            },
            filter.sensitive_where || [],
            (next) => {
              filter.sensitive_where = next || [];
              onChange({ ...filter });
            },
            context
          )
        );
        wrap.append(
          this.localSelect(
            "Sensitive match mode",
            filter.sensitive_mode || "all",
            [
              ["all", "All conditions"],
              ["any", "Any condition"],
            ],
            (next) => {
              filter.sensitive_mode = next;
              onChange({ ...filter });
            }
          )
        );
      }
      const remove = button("Remove media filter", "button ghost small is-danger");
      remove.addEventListener("click", () => {
        onChange(undefined);
        this.renderInspector();
      });
      wrap.append(remove);
      return wrap;
    }

    languageDetectControl(value, onChange) {
      const wrap = node("div", "feed-editor-optional");
      if (!value || typeof value !== "object") {
        const add = button("Add language detection");
        add.addEventListener("click", () => {
          onChange({ paths: [], strip_html: true, reliable_only: false, allowed: [], set: [] });
          this.renderInspector();
        });
        wrap.append(node("p", "small muted", "Language detection is off."), add);
        return wrap;
      }
      const spec = { ...value };
      const addList = (container, key, label, placeholder) => {
        container.append(
          this.renderField(
            {
              key,
              label,
              kind: "string_list",
              options: [],
              add_label: "Add",
              placeholder,
            },
            spec[key] || [],
            (next) => {
              spec[key] = next || [];
              onChange({ ...spec });
            },
            {}
          )
        );
      };
      const paths = node("div", "feed-editor-field-block");
      addList(paths, "paths", "Text paths", "title");
      wrap.append(paths);
      wrap.append(
        this.basicCheck("Strip HTML before detecting", spec.strip_html, (checked) => {
          spec.strip_html = checked;
          onChange({ ...spec });
        })
      );
      wrap.append(
        this.basicCheck("Only reliable detections", spec.reliable_only, (checked) => {
          spec.reliable_only = checked;
          onChange({ ...spec });
        })
      );
      const allowed = node("div", "feed-editor-field-block");
      addList(allowed, "allowed", "Drop unless language is", "en");
      wrap.append(allowed);
      const set = node("div", "feed-editor-field-block");
      addList(set, "set", "Only write these languages", "en");
      wrap.append(set);
      const remove = button("Remove language detection", "button ghost small is-danger");
      remove.addEventListener("click", () => {
        onChange(undefined);
        this.renderInspector();
      });
      wrap.append(remove);
      return wrap;
    }

    authControl(value, onChange) {
      const wrap = node("div", "feed-editor-optional");
      if (!value || typeof value !== "object") {
        const add = button("Add authentication");
        add.addEventListener("click", () => {
          onChange({ credential: null, inject: null, name: null });
          this.renderInspector();
        });
        wrap.append(node("p", "small muted", "No authentication for this step."), add);
        return wrap;
      }
      const auth = { ...value };
      const grid = node("div", "feed-editor-grid");
      grid.append(
        this.renderField(
          {
            key: "credential",
            label: "Connection",
            kind: "credential",
            options: [],
            help: "Empty uses the source-level connection.",
          },
          auth.credential,
          (next) => {
            if (next) auth.credential = next;
            else delete auth.credential;
            onChange({ ...auth });
          },
          {}
        )
      );
      grid.append(
        this.localSelect(
          "Injection override",
          auth.inject || "",
          [
            ["", "Use connection default"],
            ["bearer", "Bearer token"],
            ["header", "Custom header"],
            ["query", "Query parameter"],
          ],
          (next) => {
            if (next) auth.inject = next;
            else delete auth.inject;
            onChange({ ...auth });
            this.renderInspector();
          }
        )
      );
      grid.append(
        this.localText(
          "Header or parameter name",
          auth.name || "",
          (next) => {
            if (next) auth.name = next;
            else delete auth.name;
            onChange({ ...auth });
          },
          "Optional override"
        )
      );
      wrap.append(grid);
      const remove = button("Remove authentication", "button ghost small is-danger");
      remove.addEventListener("click", () => {
        onChange(undefined);
        this.renderInspector();
      });
      wrap.append(remove);
      return wrap;
    }

    localText(labelText, value, onChange, placeholder = "") {
      const label = node("label", "field");
      label.append(node("span", "", labelText));
      const element = input("text");
      element.value = value ?? "";
      element.placeholder = placeholder;
      element.addEventListener("input", () => onChange(element.value));
      label.append(element);
      return label;
    }

    localNumber(labelText, value, onChange, min, max) {
      const label = node("label", "field");
      label.append(node("span", "", labelText));
      const element = input("number");
      element.value = value ?? "";
      if (min !== undefined) element.min = String(min);
      if (max !== undefined) element.max = String(max);
      element.addEventListener("input", () => onChange(Number(element.value)));
      label.append(element);
      return label;
    }

    localSelect(labelText, value, options, onChange) {
      const label = node("label", "field");
      label.append(node("span", "", labelText));
      const element = document.createElement("select");
      for (const [id, text] of options) element.append(option(id, text));
      element.value = value;
      element.addEventListener("change", () => onChange(element.value));
      label.append(element);
      return label;
    }

    extractControl(field, value, onChange) {
      const wrap = node("div", "feed-editor-extract");
      const current = value && typeof value === "object" ? { ...value } : { type: "json" };
      const type = current.type || "json";
      wrap.append(this.localSelect("Extraction type", type, (field.variants || []).map((entry) => [entry.id, entry.label]), (next) => {
        const variant = (field.variants || []).find((entry) => entry.id === next);
        const replacement = { type: next };
        for (const variantField of variant?.fields || []) {
          if (variantField.default !== undefined) replacement[variantField.key] = variantField.default;
          else if (variantField.required) replacement[variantField.key] = "";
        }
        onChange(replacement);
      }));
      const variant = (field.variants || []).find((entry) => entry.id === type);
      const grid = node("div", "feed-editor-grid");
      for (const variantField of variant?.fields || []) {
        grid.append(
          this.renderField(
            variantField,
            current[variantField.key],
            (next) => {
              if (next === undefined || next === "") delete current[variantField.key];
              else current[variantField.key] = next;
              onChange({ ...current });
            },
            { rerender: () => this.renderInspector() }
          )
        );
      }
      wrap.append(grid);
      return wrap;
    }

    branchListControl(value, onChange, field) {
      const branches = Array.isArray(value) ? value : [];
      const wrap = node("div", "feed-editor-branches");
      const fallbackIndex = this.selection.kind === "step" ? this.selection.index : -1;
      const fallback = this.pipeline.steps[fallbackIndex];
      branches.forEach((branch, branchIndex) => {
        const card = node("div", "feed-editor-branch");
        const head = node("div", "feed-editor-branch-head");
        head.append(node("strong", "", `Branch ${branchIndex + 1}`));
        const actions = node("div", "row");
        const up = button("↑", "icon-button");
        up.disabled = branchIndex === 0;
        up.addEventListener("click", () => {
          [branches[branchIndex - 1], branches[branchIndex]] = [
            branches[branchIndex],
            branches[branchIndex - 1],
          ];
          onChange([...branches]);
          this.renderInspector();
        });
        const down = button("↓", "icon-button");
        down.disabled = branchIndex === branches.length - 1;
        down.addEventListener("click", () => {
          [branches[branchIndex + 1], branches[branchIndex]] = [
            branches[branchIndex],
            branches[branchIndex + 1],
          ];
          onChange([...branches]);
          this.renderInspector();
        });
        const duplicate = button("Duplicate");
        duplicate.addEventListener("click", () => {
          branches.splice(branchIndex + 1, 0, core.deepClone(branch));
          onChange([...branches]);
          this.renderInspector();
        });
        const remove = button("×", "icon-button");
        remove.disabled = branches.length === 1;
        remove.addEventListener("click", () => {
          branches.splice(branchIndex, 1);
          onChange([...branches]);
          this.renderInspector();
        });
        actions.append(up, down, duplicate, remove);
        head.append(actions);
        card.append(head);

        const steps = branch.steps || [];
        steps.forEach((step, stepIndex) => {
          const item = button(
            `${stepIndex + 1}. ${core.stepLabel(step)} · ${step.id || "unnamed"}`,
            "feed-editor-branch-step"
          );
          item.addEventListener("click", () =>
            this.select({
              kind: "branchStep",
              fallbackIndex,
              branchIndex,
              stepIndex,
            })
          );
          card.append(item);
        });
        if (!steps.length) {
          card.append(node("p", "small muted", "Branch needs at least one step ending in map."));
        }
        const addSelect = document.createElement("select");
        addSelect.append(option("", "Add branch step…"));
        for (const stepMeta of this.schema.steps) {
          addSelect.append(option(stepMeta.id, stepMeta.label));
        }
        addSelect.addEventListener("change", () => {
          if (!addSelect.value) return;
          const type = addSelect.value;
          addSelect.value = "";
          const seen = [
            ...core.seenStepIds(this.pipeline.steps, fallbackIndex),
            ...core.seenStepIds(steps, steps.length),
          ];
          const id = core.uniqueId(
            type,
            [...this.collectIds(), ...steps.map((entry) => entry.id)]
          );
          const step = core.defaultStep(type, id, seen[seen.length - 1] || "");
          steps.push(step);
          branch.steps = steps;
          onChange([...branches]);
          this.select({
            kind: "branchStep",
            fallbackIndex,
            branchIndex,
            stepIndex: steps.length - 1,
          });
        });
        card.append(addSelect);
        wrap.append(card);
      });
      const add = button(field.add_label || "Add branch");
      add.addEventListener("click", () => {
        const seen = core.seenStepIds(this.pipeline.steps, fallbackIndex);
        const id = core.uniqueId("map", this.collectIds());
        branches.push({
          steps: [core.defaultStep("map", id, seen[seen.length - 1] || "")],
        });
        onChange([...branches]);
        this.renderInspector();
      });
      wrap.append(add);
      return wrap;
    }

    paginationState(target) {
      return target === "backfill" ? this.pipeline.backfill : this.pipeline.pagination;
    }

    paginationInspector(target) {
      const isBackfill = target === "backfill";
      const wrapper = this.page(
        isBackfill ? "Backfill paging" : "Pagination",
        isBackfill
          ? "Backfill walks older pages. It can differ from scheduled paging."
          : "How scheduled refreshes move through pages."
      );
      const pagination = this.paginationState(target);
      const kind = pagination?.type || "none";
      const selector = document.createElement("select");
      for (const mode of this.schema.pagination) selector.append(option(mode.id, mode.label));
      selector.value = kind;
      selector.addEventListener("change", () => {
        const next = { type: selector.value };
        if (selector.value !== "none") {
          const old = pagination || {};
          if (old.from) next.from = old.from;
          if (old.max_pages) next.max_pages = old.max_pages;
        }
        if (isBackfill) {
          this.pipeline.backfill = next;
          this.backfillLinked = false;
        } else {
          this.pipeline.pagination = next;
          if (this.backfillLinked) this.pipeline.backfill = core.deepClone(next);
        }
        this.markDirty();
        this.renderInspector();
        this.renderOutline();
        this.scheduleValidation();
      });
      const kindLabel = node("label", "field");
      kindLabel.append(node("span", "", "Pagination type"), selector);
      wrapper.append(kindLabel);
      const mode = this.schema.pagination.find((entry) => entry.id === kind);
      if (mode?.help) wrapper.append(node("p", "small muted", mode.help));
      const form = node("div", "feed-editor-form");
      for (const field of mode?.fields || []) {
        form.append(
          this.renderField(
            field,
            pagination[field.key],
            (value, options = {}) => {
              this.setPaginationField(target, field.key, value);
              this.markDirty();
              if (options.rerender) this.renderInspector();
            },
            {
              step: { type: isBackfill ? "backfill" : "pagination" },
              seen: core.seenStepIds(this.pipeline.steps, this.pipeline.steps.length),
              rerender: () => this.renderInspector(),
            }
          )
        );
      }
      wrapper.append(form);
      wrapper.append(
        this.summaryRow(
          "Backfill supported",
          this.pipeline.backfill?.type && this.pipeline.backfill.type !== "none" ? "Yes" : "No"
        )
      );
      return wrapper;
    }

    setPaginationField(target, key, value) {
      const pagination = this.paginationState(target);
      if (value === undefined || value === null || value === "") delete pagination[key];
      else if (Array.isArray(value) && !value.length) delete pagination[key];
      else pagination[key] = value;
      if (target === "pagination" && this.backfillLinked) {
        this.pipeline.backfill = core.deepClone(this.pipeline.pagination);
      }
    }

    backfillInspector() {
      const wrapper = this.page(
        "Backfill",
        "Backfill is optional. When enabled, the source gains an Older action."
      );
      const check = node("label", "feed-check");
      const box = input("checkbox");
      box.checked = this.backfillLinked;
      box.addEventListener("change", () => {
        this.backfillLinked = box.checked;
        if (box.checked) {
          this.pipeline.backfill = core.deepClone(this.pipeline.pagination);
        }
        this.markDirty();
        this.renderInspector();
        this.scheduleValidation();
      });
      check.append(box, node("span", "", "Same as scheduled pagination"));
      wrapper.append(check);
      if (this.backfillLinked) {
        wrapper.append(
          node(
            "p",
            "small muted",
            "Backfill copies the scheduled pagination settings. Changes to pagination are applied here automatically."
          )
        );
        wrapper.append(
          this.summaryRow("Type", this.pipeline.pagination?.type || "none"),
          this.summaryRow("From", this.pipeline.pagination?.from || "—")
        );
      } else {
        wrapper.append(this.paginationInspector("backfill"));
      }
      return wrapper;
    }

    limitsInspector() {
      const wrapper = this.page(
        "Limits",
        "Limits bound one fetch. Empty fields use the backend defaults."
      );
      const form = node("div", "feed-editor-grid");
      for (const field of this.schema.limits) {
        form.append(
          this.renderField(
            field,
            this.pipeline.limits?.[field.key],
            (value) => {
              if (value === undefined || value === "") delete this.pipeline.limits[field.key];
              else this.pipeline.limits[field.key] = value;
              this.markDirty();
            },
            { step: { type: "limits" } }
          )
        );
      }
      wrapper.append(form);
      return wrapper;
    }

    outputInspector() {
      const wrapper = this.page(
        "Output",
        "Content mode controls how items are presented. Article is the safe default."
      );
      const form = node("div", "feed-editor-grid");
      for (const field of this.schema.output) {
        form.append(
          this.renderField(
            field,
            this.pipeline.output?.[field.key],
            (value) => {
              if (!this.pipeline.output) this.pipeline.output = {};
              this.pipeline.output[field.key] = value || "article";
              this.markDirty();
            },
            { step: { type: "output" } }
          )
        );
      }
      wrapper.append(form);
      return wrapper;
    }

    renderHealth() {
      if (!this.health) return;
      this.health.replaceChildren();
      this.health.append(node("h3", "feed-editor-health-title", "Health"));

      const validation = node("section", "feed-editor-health-section");
      validation.append(node("p", "feed-editor-health-heading", "Validation"));
      if (!this.errors.length) {
        validation.append(node("p", "small muted", "No validation errors."));
      } else {
        const list = node("div", "feed-editor-errors");
        for (const error of this.errors) {
          const item = button(error.message || "Pipeline error", "feed-editor-error");
          item.addEventListener("click", () => this.focusError(error));
          list.append(item);
        }
        validation.append(list);
      }
      if (this.pipeline && !core.finalStepIsValid(this.pipeline.steps)) {
        validation.append(
          node(
            "p",
            "small feed-editor-warning",
            "The pipeline must end in Map items, Feed read, Fallback, or Sample."
          )
        );
      }
      this.health.append(validation);

      const traceSection = node("section", "feed-editor-health-section");
      traceSection.append(node("p", "feed-editor-health-heading", "Trace"));
      if (!this.traceResult) {
        traceSection.append(
          node("p", "small muted", "Run Trace to fetch up to three items and inspect step output.")
        );
      } else {
        if (this.traceResult.host) {
          traceSection.append(node("p", "small muted mono", this.traceResult.host));
        }
        const timeline = node("div", "feed-editor-trace");
        for (const step of this.traceResult.steps || []) {
          const row = node("details", "feed-editor-trace-step");
          const summary = document.createElement("summary");
          const status = step.not_modified
            ? "not modified"
            : step.items === null || step.items === undefined
              ? step.type
              : `${step.items} item(s)`;
          summary.textContent = `${step.id} · ${step.type} · ${status}`;
          row.append(summary);
          if (step.output_preview !== undefined && step.output_preview !== null) {
            const preview = document.createElement("pre");
            preview.className = "feed-editor-trace-preview mono";
            preview.textContent = JSON.stringify(step.output_preview, null, 2);
            row.append(preview);
            if (this.tracePaths.length) {
              const select = document.createElement("select");
              select.append(option("", "Use a path from this trace…"));
              for (const path of core.collectPaths(step.output_preview)) {
                select.append(option(path, path));
              }
              select.addEventListener("change", () => {
                if (!select.value) return;
                if (this.lastPath?.input?.isConnected) {
                  this.insertPathInto(
                    this.lastPath.input,
                    select.value,
                    this.lastPath.template
                  );
                } else {
                  this.copyPath(select.value);
                }
                select.value = "";
              });
              row.append(select);
            }
          }
          timeline.append(row);
        }
        traceSection.append(timeline);
        if (this.traceResult.warnings?.length) {
          for (const warning of this.traceResult.warnings) {
            traceSection.append(node("p", "small feed-editor-warning", warning));
          }
        }
        if (this.traceResult.items?.length) {
          const items = node("div", "feed-editor-trace-items");
          items.append(node("p", "feed-editor-health-heading", "Sample items"));
          for (const item of this.traceResult.items.slice(0, 3)) {
            const entry = node("div", "feed-editor-trace-item");
            entry.append(node("strong", "", item.title || "(untitled)"));
            if (item.url) entry.append(node("span", "small muted mono", item.url));
            items.append(entry);
          }
          traceSection.append(items);
        }
      }
      this.health.append(traceSection);
    }

    copyPath(path) {
      const text = path;
      if (navigator.clipboard?.writeText) {
        navigator.clipboard.writeText(text).then(
          () => this.setStatus(`Copied path: ${text}`, "good"),
          () => this.setStatus(`Path: ${text}`)
        );
      } else {
        this.setStatus(`Path: ${text}`);
      }
    }

    focusError(error) {
      const path = error.path || "";
      if (path.startsWith("pagination.")) {
        this.select({ kind: "pagination" });
        return;
      }
      if (path.startsWith("backfill.")) {
        this.select({ kind: "backfill" });
        return;
      }
      if (path.startsWith("limits.")) {
        this.select({ kind: "limits" });
        return;
      }
      if (path.startsWith("output.")) {
        this.select({ kind: "output" });
        return;
      }
      const type = path.split(".")[0];
      const index = this.pipeline.steps.findIndex((step) => step.type === type);
      if (index >= 0) {
        this.select({ kind: "step", index });
        return;
      }
      this.select({ kind: "basics" });
    }

    async validate({ quiet = false } = {}) {
      if (!this.pipeline.steps.length) {
        this.errors = [{ path: "", message: "Add at least one pipeline step." }];
        this.renderHealth();
        this.setStatus("Pipeline needs at least one step.", "bad");
        return false;
      }
      if (!quiet) this.setStatus("Validating…");
      try {
        const result = await this.options.api(
          "POST",
          "/api/v1/sources/pipeline/validate",
          this.config()
        );
        if (result?.valid) {
          this.errors = [];
          this.renderHealth();
          this.setStatus("Pipeline is valid.", "good");
          if (!quiet && (this.selection.kind === "step" || this.selection.kind === "branchStep")) {
            this.renderInspector();
          }
          return true;
        }
        this.errors =
          Array.isArray(result?.errors) && result.errors.length
            ? result.errors
            : [{ path: "", message: "The pipeline is invalid." }];
        this.renderHealth();
        if (!quiet && (this.selection.kind === "step" || this.selection.kind === "branchStep")) {
          this.renderInspector();
        }
        this.setStatus(this.errors[0]?.message || "Pipeline is invalid.", "bad");
        return false;
      } catch (error) {
        this.errors = [{ path: "", message: this.options.errorMessage(error) }];
        this.renderHealth();
        this.setStatus(this.errors[0].message, "bad");
        return false;
      }
    }

    async trace() {
      const valid = await this.validate({ quiet: true });
      if (!valid) return;
      this.setStatus("Tracing…");
      try {
        const result = await this.options.api("POST", "/api/v1/sources/pipeline/trace", {
          ...this.config(),
          max_items: 3,
          include_outputs: true,
        });
        this.traceResult = result;
        this.tracePaths = [];
        for (const step of result?.steps || []) {
          if (!step.output_preview) continue;
          for (const path of core.collectPaths(step.output_preview)) {
            if (!this.tracePaths.includes(path)) this.tracePaths.push(path);
          }
        }
        this.tracePaths = this.tracePaths.slice(0, 120);
        this.renderHealth();
        this.renderInspector();
        this.setStatus(
          result?.items?.length
            ? `Trace returned ${result.items.length} item(s).`
            : "Trace completed with no items.",
          result?.items?.length ? "good" : ""
        );
      } catch (error) {
        this.setStatus(this.options.errorMessage(error), "bad");
      }
    }

    async save() {
      const valid = await this.validate({ quiet: true });
      if (!valid) return;
      const name =
        this.meta.name.trim() ||
        this.example(this.template)?.label ||
        this.source?.name ||
        "Pipeline source";
      const retentionRaw = String(this.meta.retentionDays ?? "").trim();
      const retention = retentionRaw ? Number(retentionRaw) : null;
      if (
        retention !== null &&
        (!Number.isInteger(retention) || retention < 1 || retention > 3650)
      ) {
        this.setStatus("Retention must be between 1 and 3650 days.", "bad");
        return;
      }
      const body = {
        config: this.config(),
        name,
        labels: this.meta.labels || [],
        enabled: Boolean(this.meta.enabled),
        hidden: Boolean(this.meta.hidden),
        folder_id: this.meta.folderId || "",
        interval_seconds: Math.max(60, Math.round((Number(this.meta.intervalMinutes) || 15) * 60)),
        retention_days: retention,
      };
      this.setStatus(this.source ? "Saving changes…" : "Creating source…");
      try {
        if (this.source) {
          await this.options.api(
            "PATCH",
            `/api/v1/sources/${encodeURIComponent(this.source.id)}`,
            body
          );
        } else {
          await this.options.api("POST", "/api/v1/sources", { kind: "pipeline", ...body });
        }
        this.clearDraft();
        this.dirty = false;
        this.pendingDraft = null;
        this.savedSnapshot = JSON.stringify(this.snapshot());
        await this.options.onSaved?.({ created: !this.source });
        this.finishClose();
      } catch (error) {
        this.setStatus(this.options.errorMessage(error), "bad");
      }
    }

    async remove() {
      if (!this.source) return;
      const confirmed = await this.options.showConfirm({
        title: "Delete source?",
        message: `Delete “${this.source.name}” and its items? This cannot be undone.`,
        confirmLabel: "Delete source",
        danger: true,
      });
      if (!confirmed) return;
      try {
        await this.options.api(
          "DELETE",
          `/api/v1/sources/${encodeURIComponent(this.source.id)}`
        );
        this.clearDraft();
        await this.options.onDeleted?.();
        this.finishClose();
      } catch (error) {
        this.setStatus(this.options.errorMessage(error), "bad");
      }
    }

    async applyExample(id) {
      const example = this.example(id);
      if (!example) return;
      if (this.isDirty() || this.pipeline?.steps?.length) {
        const confirmed = await this.options.showConfirm({
          title: "Replace the current pipeline?",
          message: `Apply the “${example.label}” example and replace the current draft?`,
          confirmLabel: "Apply example",
        });
        if (!confirmed) return;
      }
      this.pipeline = this.normalizePipeline(example.pipeline);
      this.template = example.id;
      this.params = core.deepClone(example.params || {});
      this.errors = [];
      this.traceResult = null;
      this.tracePaths = [];
      this.backfillLinked =
        this.pipeline.pagination.type !== "none" &&
        core.pipelinesEqual(this.pipeline.pagination, this.pipeline.backfill);
      if (!this.meta.name) this.meta.name = example.name || example.label;
      if (!this.meta.labels?.length && example.labels?.length) {
        this.meta.labels = [...example.labels];
      }
      this.meta.intervalMinutes = Math.max(
        1,
        Math.round((example.interval_seconds || example.default_interval_seconds || 1800) / 60)
      );
      this.selection = { kind: "basics" };
      this.markDirty();
      this.render();
      this.setStatus(`Example loaded: ${example.label}.`, "good");
    }

    exportJson() {
      const payload = {
        version: 1,
        pipeline: this.pipeline,
        template: this.template,
        params: this.params,
        name: this.meta.name,
        labels: this.meta.labels,
      };
      const blob = new Blob([JSON.stringify(payload, null, 2)], {
        type: "application/json",
      });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = `${core.slugify(this.meta.name || this.template || "pipeline")}.json`;
      document.body.append(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
      this.setStatus("Pipeline exported.", "good");
    }

    async importJson(event) {
      const file = event.target?.files?.[0];
      if (event.target) event.target.value = "";
      if (!file) return;
      try {
        const text = await file.text();
        const parsed = JSON.parse(text);
        const pipeline =
          parsed?.pipeline && typeof parsed.pipeline === "object" ? parsed.pipeline : parsed;
        if (!pipeline || !Array.isArray(pipeline.steps)) {
          throw new Error("That file does not contain a pipeline document.");
        }
        if (this.isDirty() || this.pipeline?.steps?.length) {
          const confirmed = await this.options.showConfirm({
            title: "Replace the current pipeline?",
            message: "Import this pipeline and replace the current draft?",
            confirmLabel: "Import pipeline",
          });
          if (!confirmed) return;
        }
        this.pipeline = this.normalizePipeline(pipeline);
        this.template = parsed?.template || null;
        this.params = core.deepClone(parsed?.params || {});
        if (parsed?.name) this.meta.name = parsed.name;
        if (Array.isArray(parsed?.labels)) this.meta.labels = parsed.labels;
        this.errors = [];
        this.traceResult = null;
        this.tracePaths = [];
        this.selection = { kind: "basics" };
        this.markDirty();
        this.render();
        this.setStatus("Pipeline imported.", "good");
      } catch (error) {
        this.setStatus(this.options.errorMessage(error), "bad");
      }
    }
  }

  root.FeedSourceEditor = {
    create: (options) => new SourceEditor(options),
  };
})(window);
