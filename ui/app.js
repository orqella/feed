(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const prefersReducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

  const state = {
    context: null,
    meta: null,
    status: null,
    sources: [],
    folders: [],
    credentials: [],
    channels: [],
    items: [],
    cursor: null,
    counts: { unread: 0, total: 0 },
    channel: "for-you",
    channelViewId: null,
    source: null,
    search: "",
    loading: false,
    loadToken: 0,
    openToken: 0,
    relatedToken: 0,
    aiTimer: null,
    activeIndex: -1,
    selected: null,
    manageOpen: false,
    manageReturnFocus: null,
    openedAt: 0,
    readTimer: null,
    editSourceId: null,
    editChannelId: null,
    currentKind: null,
    pipelineDirty: false,
    customPipeline: false,
    presets: new Map(),
    channelPreviewTimer: null,
    impressionIds: new Set(),
    searchTimer: null,
    statusTimer: null,
    readerWidth: 460,
    railWidth: 238,
    rankStatus: null,
    readerMode: false,
    modalReturnFocus: null,
    mediaPrefix: null,
    mediaPrefixExpires: 0,
    mediaPrefixPromise: null,
    confirmResolver: null,
    sourceMenuId: null,
    sourceMenuReturnFocus: null,
    channelMenuId: null,
    channelMenuReturnFocus: null,
    folderMenuId: null,
    folderMenuReturnFocus: null,
    showHiddenSources: false,
    blurSensitiveThumbnails: true,
    sourcesExpanded: false,
    collapsedFolders: new Set(),
    manageExpandedFolders: new Set(),
    editFolderId: null,
    configImport: null,
  };

  const api = (method, path, body) =>
    window.orqella.call(
      "backend.request",
      body === undefined ? { method, path } : { method, path, body }
    );

  const errorMessage = (error) => {
    const nested = error?.error?.message;
    return String(nested || error?.message || error || "Something went wrong.");
  };

  const setText = (id, value) => {
    const element = $(id);
    if (element) element.textContent = value;
  };

  const showToast = (message, tone = "ok", action = null) => {
    const toast = $("feed-toast");
    if (!toast) return;
    toast.replaceChildren();
    const text = document.createElement("span");
    text.textContent = message;
    toast.append(text);
    if (action) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "feed-toast-action";
      button.textContent = action.label;
      button.addEventListener("click", () => {
        toast.hidden = true;
        action.run();
      });
      toast.append(button);
    }
    toast.dataset.tone = tone;
    toast.hidden = false;
    window.clearTimeout(showToast.timer);
    showToast.timer = window.setTimeout(() => {
      toast.hidden = true;
    }, 6000);
  };

  const showError = (error) => {
    const message = errorMessage(error);
    const banner = $("feed-error");
    if (banner) banner.hidden = false;
    setText("feed-error-text", message);
  };

  const clearError = () => {
    const banner = $("feed-error");
    if (banner) banner.hidden = true;
  };

  const safeLink = (value) => {
    if (typeof value !== "string") return null;
    try {
      const url = new URL(value);
      if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) {
        return null;
      }
      return url.toString();
    } catch {
      return null;
    }
  };

  const openExternalUrl = (value) => {
    const href = safeLink(value);
    if (!href) return false;
    const link = document.createElement("a");
    link.href = href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    document.body.append(link);
    link.click();
    link.remove();
    return true;
  };

  const loadMediaPrefix = async (force = false) => {
    if (!state.meta?.features?.remote_images) return null;
    if (
      !force &&
      state.mediaPrefix &&
      Date.now() < state.mediaPrefixExpires
    ) {
      return state.mediaPrefix;
    }
    if (!force && state.mediaPrefixPromise) return state.mediaPrefixPromise;
    state.mediaPrefixPromise = window.orqella
      .call("media.capability", { ttl_secs: 21600 })
      .then((result) => {
        state.mediaPrefix =
          typeof result?.prefix === "string" && result.prefix.endsWith("/")
            ? result.prefix
            : null;
        const ttl = Math.max(60, Number(result?.expires_in) || 21600);
        state.mediaPrefixExpires = Date.now() + (ttl - 120) * 1000;
        return state.mediaPrefix;
      })
      .catch(() => {
        state.mediaPrefix = null;
        state.mediaPrefixExpires = 0;
        return null;
      })
      .finally(() => {
        state.mediaPrefixPromise = null;
      });
    return state.mediaPrefixPromise;
  };

  const mediaUrl = (value, full = false) => {
    if (!state.meta?.features?.remote_images) return null;
    const safe = safeLink(value);
    if (!safe || !state.mediaPrefix || Date.now() >= state.mediaPrefixExpires) {
      return null;
    }
    return `${state.mediaPrefix}media?url=${encodeURIComponent(safe)}${
      full ? "&full=true" : ""
    }`;
  };

  const resolveLink = (value, base) => {
    if (typeof value !== "string" || !value) return value;
    try {
      return base ? new URL(value, base).toString() : value;
    } catch {
      return value;
    }
  };

  const fmtNumber = (value) => {
    const number = Number(value);
    if (!Number.isFinite(number)) return "—";
    if (number >= 1000) return `${(number / 1000).toFixed(number >= 10000 ? 0 : 1)}k`;
    return String(number);
  };

  const fmtBytes = (value) => {
    const bytes = Number(value) || 0;
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  };

  const fmtRelative = (value) => {
    if (!value) return "";
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return "";
    const seconds = Math.max(0, (Date.now() - date.getTime()) / 1000);
    if (seconds < 60) return "now";
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `${minutes}m`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `${hours}h`;
    const days = Math.floor(hours / 24);
    if (days < 30) return `${days}d`;
    return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
  };

  const fmtAgo = (value) => {
    const relative = fmtRelative(value);
    return relative === "now" ? "just now" : `${relative} ago`;
  };

  const fmtNext = (value) => {
    if (!value) return "";
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return "";
    const seconds = Math.max(0, (date.getTime() - Date.now()) / 1000);
    if (seconds < 90) return "soon";
    const minutes = Math.round(seconds / 60);
    if (minutes < 90) return `${minutes}m`;
    const hours = Math.round(minutes / 60);
    if (hours < 36) return `${hours}h`;
    return `${Math.round(hours / 24)}d`;
  };

  const fmtDateTime = (value) => {
    if (!value) return "";
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  };

  const channelMeta = (id = state.channel) =>
    state.channels.find((channel) => channel.id === id);

  const activeChannelView = () => {
    const channel = channelMeta();
    if (!channel?.views?.length || !state.channelViewId) return null;
    return channel.views.find((view) => view.id === state.channelViewId) || null;
  };

  const channelTitle = () => {
    if (state.source) {
      return state.sources.find((source) => source.id === state.source)?.name || "Source";
    }
    const channel = channelMeta();
    if (channel) return channel.name;
    if (state.channel === "saved") return "Saved";
    if (state.channel === "all") return "All items";
    if (state.channel === "today") return "Today";
    return "For You";
  };

  const channelEyebrow = () => {
    if (state.search) return "Search";
    if (state.source) return "Source";
    if (state.channel === "saved") return "Saved for later";
    if (state.channel === "all") return "Everything";
    if (state.channel === "for-you") return "Your feed";
    if (state.channel === "today") return "Last 24 hours";
    return "Channel";
  };

  const channelTotal = (channel) => channel?.total_count ?? 0;

  const channelIsRanked = () =>
    Boolean(
      state.meta?.features?.recommendations &&
        !state.search &&
        !state.source &&
        channelMeta()?.sort === "recommended"
    );

  const updateModeChip = () => {
    const chip = $("feed-mode-chip");
    if (!chip) return;
    const channel = channelMeta();
    if (channel?.sort === "top") {
      chip.textContent = "Top engagement";
    } else if (channelIsRanked()) {
      chip.textContent = "Ranked locally";
    } else {
      chip.textContent = "Chronological";
    }
  };

  const renderChannelViews = () => {
    const container = $("feed-channel-views");
    if (!container) return;
    const channel = channelMeta();
    const views = channel?.views || [];
    if (!views.length || state.source) {
      container.hidden = true;
      container.replaceChildren();
      return;
    }
    if (
      state.channelViewId &&
      !views.some((view) => view.id === state.channelViewId)
    ) {
      state.channelViewId = null;
    }
    const chip = (label, viewId, title) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "chip";
      button.textContent = label;
      button.title = title;
      button.dataset.active = String(
        viewId ? state.channelViewId === viewId : !state.channelViewId
      );
      button.setAttribute(
        "aria-pressed",
        String(viewId ? state.channelViewId === viewId : !state.channelViewId)
      );
      button.addEventListener("click", () => {
        const next = viewId && state.channelViewId !== viewId ? viewId : null;
        if (next === state.channelViewId) return;
        state.channelViewId = next;
        if (state.selected || state.manageOpen) closeReader();
        updateHeader();
        loadItems({ reset: true });
      });
      return button;
    };
    container.replaceChildren(
      chip("All", null, "Show every item in this channel"),
      ...views.map((view) => chip(view.name, view.id, `Filter: ${view.name}`))
    );
    container.hidden = false;
  };

  const updateHeader = () => {
    const view = activeChannelView();
    setText("feed-view-title", state.search ? `“${state.search}”` : channelTitle());
    setText(
      "feed-view-eyebrow",
      view ? `${channelEyebrow()} · ${view.name}` : channelEyebrow()
    );
    updateModeChip();
    renderChannelViews();
    document.querySelectorAll(".feed-channel").forEach((button) => {
      const active = !state.source && button.dataset.channel === state.channel;
      button.dataset.active = String(active);
      if (active) {
        button.setAttribute("aria-current", "page");
      } else {
        button.removeAttribute("aria-current");
      }
    });
    document.querySelectorAll(".feed-source-row").forEach((button) => {
      button.dataset.active = String(button.dataset.source === state.source);
    });
  };

  const updateCounts = () => {
    const active = channelMeta();
    const total = state.counts.total ?? channelTotal(active);
    setText("feed-item-count", `${fmtNumber(total)} items`);
    document.querySelectorAll("[data-count]").forEach((element) => {
      const channel = channelMeta(element.dataset.count);
      element.textContent = fmtNumber(channelTotal(channel));
    });
  };

  const withVisibility = (path) => {
    if (!state.showHiddenSources) return path;
    return `${path}${path.includes("?") ? "&" : "?"}include_hidden_sources=true`;
  };

  const updateSemanticStatus = () => {
    const element = $("feed-semantic-status");
    if (!element) return;
    const semantic = state.status?.semantic;
    element.dataset.tone = "";
    if (!semantic) {
      element.textContent = "";
      return;
    }
    if (!semantic.enabled) {
      element.textContent = "Semantic embeddings: off.";
      return;
    }
    if (semantic.error) {
      element.textContent = `Semantic model: ${semantic.error}`;
      element.dataset.tone = "bad";
      return;
    }
    if (!semantic.ready) {
      element.textContent = `Semantic model: preparing… ${fmtNumber(
        semantic.pending_items || 0
      )} items pending.`;
      return;
    }
    const pieces = [
      "Semantic model: ready",
      `${fmtNumber(semantic.embedded_items || 0)} items embedded`,
    ];
    if (semantic.clusters) pieces.push(`${fmtNumber(semantic.clusters)} semantic clusters`);
    if (semantic.pending_items) pieces.push(`${fmtNumber(semantic.pending_items)} pending`);
    element.textContent = `${pieces.join(" · ")}.`;
  };

  const updateAutoRefreshButton = () => {
    const button = $("feed-auto-refresh");
    if (!button) return;
    const enabled = state.status?.scheduler?.auto_refresh !== false;
    button.textContent = enabled ? "Auto: on" : "Auto: off";
    button.dataset.off = String(!enabled);
    button.setAttribute("aria-pressed", String(enabled));
    button.title = enabled
      ? "Automatic source refresh is on. Click to pause it."
      : "Automatic source refresh is paused. Manual refresh still works.";
  };

  const feedAiErrorMessage = (error) => {
    const message = errorMessage(error);
    if (/permission|agent/i.test(message)) {
      return `${message.replace(/[.!?]$/, "")}. Approve the Agent permission in Settings → Modules → Feed, then try again.`;
    }
    return message;
  };

  const feedAiContext = () => {
    const kinds = (state.meta?.source_kinds || [])
      .filter((kind) => kind.available)
      .map((kind) => kind.kind);
    const channels = state.channels
      .filter((channel) => !channel.builtin)
      .map((channel) => channel.name);
    const folders = state.folders.map((folder) => folder.name);
    return [
      `Current Feed state: ${state.sources.length} sources, ${channels.length} custom channels, ${folders.length} folders.`,
      `Available source kinds: ${kinds.join(", ") || "unknown"}.`,
      channels.length ? `Custom channels: ${channels.slice(0, 30).join(", ")}.` : "",
      folders.length ? `Folders: ${folders.slice(0, 40).join(", ")}.` : "",
      "Call module_feed_state for exact ids and module_feed_catalog for config schemas and presets.",
    ]
      .filter(Boolean)
      .join("\n");
  };

  const pollFeedAi = (id) => {
    clearTimeout(state.aiTimer);
    window.orqella
      .call("agent.status", { id })
      .then(async (job) => {
        const status = $("feed-ai-status");
        const log = $("feed-ai-log");
        const run = $("feed-ai-run");
        const text = (job.log || "").slice(-6000);
        if (log) {
          log.textContent = text;
          log.hidden = !text;
          log.scrollTop = log.scrollHeight;
        }
        if (job.status === "succeeded") {
          if (status) status.textContent = "Feed updated.";
          if (run) run.disabled = false;
          $("feed-ai-prompt").value = "";
          showToast("Feed updated by AI");
          await Promise.all([
            loadSources(),
            loadChannels(),
            loadItems({ reset: true }),
            loadStatus(),
          ]);
          return;
        }
        if (job.status === "failed") {
          if (status) status.textContent = feedAiErrorMessage(job.error || "Agent failed.");
          if (run) run.disabled = false;
          return;
        }
        if (status) status.textContent = `Agent ${job.status || "running"}…`;
        state.aiTimer = window.setTimeout(() => pollFeedAi(id), 2000);
      })
      .catch((error) => {
        const status = $("feed-ai-status");
        const run = $("feed-ai-run");
        if (status) status.textContent = feedAiErrorMessage(error);
        if (run) run.disabled = false;
      });
  };

  const runFeedAi = async () => {
    const prompt = String($("feed-ai-prompt")?.value || "").trim();
    const status = $("feed-ai-status");
    const log = $("feed-ai-log");
    const run = $("feed-ai-run");
    if (log) {
      log.textContent = "";
      log.hidden = true;
    }
    if (!prompt) {
      if (status) status.textContent = "Describe what you want the agent to add or change.";
      $("feed-ai-prompt")?.focus();
      return;
    }
    const root = state.status?.data_dir;
    if (!root) {
      if (status) status.textContent = "The Feed data directory is unavailable. Reload the page and try again.";
      return;
    }
    if (run) run.disabled = true;
    if (status) status.textContent = "Starting the configured agent…";
    const instruction = `You are updating the Feed module in Orqella. Work in this Feed data directory. Do not edit files or feed.db directly.\n\nUser request:\n${prompt}\n\n${feedAiContext()}\n\nUse these Orqella Feed MCP tools:\n- module_feed_state: read current sources, channels, folders, and credentials. Call this first.\n- module_feed_catalog: read source kinds, config fields, presets, and channel filter/view schemas. Call this before creating anything.\n- module_feed_create_source, module_feed_create_channel, module_feed_add_sources_to_channel, module_feed_create_folder: make the requested changes.\n\nRules:\n- Preserve existing sources, channels, and folders unless the request asks to remove them.\n- Do not put secrets in source configs. Use an existing credential id or tell the user to add a provider connection in Sources and data.\n- Mutating Feed MCP tools require Orqella's MCP dev profile. If they are unavailable, tell the user what to enable instead of editing files or the database.\n- Make only the requested changes, then summarize exactly what changed.`;
    try {
      const job = await window.orqella.hooks.run("agent.prompt", {
        prompt: instruction,
        root,
        open: true,
        wait_ms: 8000,
        node: state.context?.node?.id || "local",
      });
      if (job.open_error) {
        if (status) status.textContent = `Agent started, but could not open the conversation: ${job.open_error}`;
      } else if (job.session_id) {
        if (status) status.textContent = "Opened in the conversation viewer. Agent running…";
      } else {
        if (status) status.textContent = `Agent ${String(job.id || "").slice(0, 8)} running…`;
      }
      pollFeedAi(job.id);
    } catch (error) {
      if (status) status.textContent = feedAiErrorMessage(error);
      if (run) run.disabled = false;
    }
  };

  const loadStatus = async () => {
    try {
      state.status = await api("GET", withVisibility("/api/v1/status"));
      updateAutoRefreshButton();
      updateCounts();
      updateSemanticStatus();
      if (state.manageOpen) updateMaintenanceDescription();
    } catch {
      // The list view already renders a useful error; status is supplementary.
    }
  };

  const renderRankStatus = () => {
    const element = $("feed-rank-status");
    const reset = $("feed-rank-reset");
    if (!element) return;
    const rank = state.rankStatus;
    if (!rank) {
      element.textContent = "Learned ranking: unavailable";
      if (reset) reset.disabled = true;
      return;
    }
    if (state.meta?.features?.recommendations === false) {
      element.textContent =
        "Personal ranking is off in module settings. Learned history can still be reset.";
      if (reset) reset.disabled = !rank.learned_events;
      return;
    }
    if (!rank.learned_events) {
      element.textContent =
        "Learned ranking: no online updates yet. Your next save, hide, more/less, or decisive dwell starts it.";
      if (reset) reset.disabled = true;
      return;
    }
    element.textContent = `Learned ranking: based on ${fmtNumber(
      rank.learned_events
    )} interactions · ${Math.round(rank.blend * 100)}% blend · ${fmtNumber(
      rank.weights
    )} learned signals`;
    if (reset) reset.disabled = false;
  };

  const loadRankStatus = async () => {
    try {
      state.rankStatus = await api("GET", "/api/v1/rank/status");
      renderRankStatus();
    } catch {
      state.rankStatus = null;
      renderRankStatus();
    }
  };

  const resetRank = async () => {
    const confirmed = await showConfirm({
      title: "Reset learned ranking?",
      message:
        "This clears learned weights and interaction history. Read, saved, and hidden state stays.",
      confirmLabel: "Reset ranking",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await api("POST", "/api/v1/rank/reset");
      closeReader();
      await Promise.all([loadRankStatus(), loadItems({ reset: true }), loadStatus()]);
      showToast("Learned ranking reset");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const loadMeta = async () => {
    state.meta = await api("GET", "/api/v1/meta");
    state.presets = new Map(
      (state.meta?.source_presets || []).map((group) => [group.kind, group.presets || []])
    );
    updateModeChip();
    renderSourceExamples();
    populateConnectorSelect();
  };

  const loadSources = async () => {
    const [payload, folderPayload, credentialPayload] = await Promise.all([
      api("GET", "/api/v1/sources"),
      api("GET", "/api/v1/folders").catch(() => ({ folders: [] })),
      api("GET", "/api/v1/credentials").catch(() => ({ credentials: [] })),
    ]);
    state.sources = Array.isArray(payload?.sources) ? payload.sources : [];
    state.folders = Array.isArray(folderPayload?.folders) ? folderPayload.folders : [];
    state.credentials = Array.isArray(credentialPayload?.credentials)
      ? credentialPayload.credentials
      : [];
    setText("feed-sources-count", fmtNumber(state.sources.length));
    const knownFolders = new Set(state.folders.map((folder) => folder.id));
    let prunedFolders = false;
    state.collapsedFolders.forEach((id) => {
      if (!knownFolders.has(id)) {
        state.collapsedFolders.delete(id);
        prunedFolders = true;
      }
    });
    if (prunedFolders) saveCollapsedFolders();
    const current = state.sources.find((source) => source.id === state.source);
    if (state.source && !current) {
      state.source = null;
      state.channel = "all";
    } else if (current?.hidden && !state.showHiddenSources) {
      state.source = null;
      state.channel = "all";
    }
    renderSources();
    renderManageSources();
    renderManageCredentials();
    renderManageChannels();
    updateCounts();
  };

  const loadChannels = async () => {
    const payload = await api("GET", withVisibility("/api/v1/channels"));
    state.channels = Array.isArray(payload?.channels) ? payload.channels : [];
    const current = state.channels.find((channel) => channel.id === state.channel);
    if (current?.hidden && !state.showHiddenSources) {
      state.channel = "for-you";
      state.channelViewId = null;
      state.source = null;
    }
    if (!state.channels.some((channel) => channel.id === state.channel)) {
      state.channel = "for-you";
      state.channelViewId = null;
    } else if (
      state.channelViewId &&
      !state.channels
        .find((channel) => channel.id === state.channel)
        ?.views?.some((view) => view.id === state.channelViewId)
    ) {
      state.channelViewId = null;
    }
    renderChannels();
    renderManageChannels();
    updateHeader();
    updateCounts();
  };

  const switchChannel = (id) => {
    if (state.selected || state.manageOpen) closeReader();
    state.channel = id;
    state.channelViewId = null;
    state.source = null;
    state.search = "";
    const search = $("feed-search");
    if (search) search.value = "";
    updateHeader();
    closeRail();
    loadItems({ reset: true });
  };

  const renderChannels = () => {
    const list = $("feed-channel-list");
    const savedSlot = $("feed-saved-slot");
    if (!list) return;
    const channels = (
      state.channels.length
        ? state.channels
        : [
            { id: "for-you", name: "For You", builtin: true, total_count: 0 },
            { id: "today", name: "Today", builtin: true, total_count: 0 },
            { id: "saved", name: "Saved", builtin: true, total_count: 0 },
          ]
    ).filter((channel) => !channel.hidden || state.showHiddenSources);

    const channelButton = (channel) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "feed-channel";
      button.dataset.channel = channel.id;
      button.dataset.builtin = String(Boolean(channel.builtin));
      button.dataset.featured = String(
        Boolean(channel.builtin && (channel.id === "for-you" || channel.id === "today"))
      );
      button.dataset.saved = String(Boolean(channel.builtin && channel.id === "saved"));
      button.dataset.enabled = String(channel.enabled !== false);
      button.dataset.hidden = String(Boolean(channel.hidden));
      button.dataset.active = String(!state.source && channel.id === state.channel);

      const name = document.createElement("span");
      name.className = "feed-channel-name";
      name.textContent = channel.name;
      button.append(name);
      const count = document.createElement("span");
      count.className = "feed-channel-count";
      count.dataset.count = channel.id;
      count.textContent = fmtNumber(channelTotal(channel));
      button.append(count);
      let longPressed = false;
      if (!channel.builtin) {
        button.setAttribute("aria-haspopup", "menu");
        let pressTimer = null;
        let pressOrigin = null;
        const cancelPress = () => {
          window.clearTimeout(pressTimer);
          pressTimer = null;
          pressOrigin = null;
        };
        button.addEventListener("contextmenu", (event) => {
          event.preventDefault();
          openChannelMenu(channel, event.clientX, event.clientY, button);
        });
        button.addEventListener("pointerdown", (event) => {
          if (event.pointerType !== "touch") return;
          cancelPress();
          longPressed = false;
          pressOrigin = { x: event.clientX, y: event.clientY };
          pressTimer = window.setTimeout(() => {
            longPressed = true;
            openChannelMenu(channel, event.clientX, event.clientY, button);
            try {
              navigator.vibrate?.(10);
            } catch {
              // Vibration is optional in sandboxed frames.
            }
            cancelPress();
          }, 550);
        });
        button.addEventListener("pointermove", (event) => {
          if (!pressOrigin) return;
          if (
            Math.abs(event.clientX - pressOrigin.x) > 10 ||
            Math.abs(event.clientY - pressOrigin.y) > 10
          ) {
            cancelPress();
          }
        });
        button.addEventListener("pointerup", cancelPress);
        button.addEventListener("pointercancel", cancelPress);
        button.addEventListener("keydown", (event) => {
          if (
            event.key === "ContextMenu" ||
            (event.shiftKey && event.key === "F10")
          ) {
            event.preventDefault();
            const rect = button.getBoundingClientRect();
            openChannelMenu(channel, rect.left, rect.bottom + 4, button);
          }
        });
      }
      button.addEventListener("click", (event) => {
        if (longPressed) {
          longPressed = false;
          event.preventDefault();
          return;
        }
        switchChannel(channel.id);
      });
      return button;
    };

    const saved = channels.find(
      (channel) => channel.builtin && channel.id === "saved"
    );
    const visible = channels.filter(
      (channel) =>
        !(channel.builtin && (channel.id === "saved" || channel.id === "all"))
    );
    list.replaceChildren(...visible.map(channelButton));
    if (savedSlot) {
      savedSlot.replaceChildren(...(saved ? [channelButton(saved)] : []));
    }
    updateCounts();
  };

  const closeSourceMenu = ({ restoreFocus = true } = {}) => {
    const menu = $("feed-source-menu");
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    state.sourceMenuId = null;
    if (restoreFocus && state.sourceMenuReturnFocus?.isConnected) {
      state.sourceMenuReturnFocus.focus();
    }
    state.sourceMenuReturnFocus = null;
  };

  const fitPopup = (menu) => {
    if (!menu || menu.hidden) return;
    const rect = menu.getBoundingClientRect();
    const left = Number.parseFloat(menu.style.left) || 8;
    const top = Number.parseFloat(menu.style.top) || 8;
    menu.style.left = `${Math.max(8, Math.min(left, window.innerWidth - rect.width - 8))}px`;
    menu.style.top = `${Math.max(8, Math.min(top, window.innerHeight - rect.height - 8))}px`;
  };

  const closeAddMenu = ({ restoreFocus = false } = {}) => {
    const menu = $("feed-add-menu");
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    $("feed-add-source")?.setAttribute("aria-expanded", "false");
    if (restoreFocus) $("feed-add-source")?.focus();
  };

  const openAddMenu = () => {
    closeItemMenu({ restoreFocus: false });
    closeChannelMenu({ restoreFocus: false });
    closeSourceMenu({ restoreFocus: false });
    closeFolderMenu({ restoreFocus: false });
    const menu = $("feed-add-menu");
    const button = $("feed-add-source");
    if (!menu || !button) return;
    const rect = button.getBoundingClientRect();
    menu.hidden = false;
    menu.style.left = `${rect.left}px`;
    menu.style.top = `${rect.bottom + 6}px`;
    fitPopup(menu);
    button.setAttribute("aria-expanded", "true");
    $("feed-add-menu-source")?.focus();
  };

  const fitSourceMenu = () => {
    const menu = $("feed-source-menu");
    if (!menu || menu.hidden) return;
    const rect = menu.getBoundingClientRect();
    const left = Number.parseFloat(menu.style.left) || 8;
    const top = Number.parseFloat(menu.style.top) || 8;
    menu.style.left = `${Math.max(8, Math.min(left, window.innerWidth - rect.width - 8))}px`;
    menu.style.top = `${Math.max(8, Math.min(top, window.innerHeight - rect.height - 8))}px`;
  };

  const closeSourceSubmenus = () => {
    for (const [submenuId, toggleId] of [
      ["feed-source-menu-channels", "feed-source-menu-add"],
      ["feed-source-menu-folders", "feed-source-menu-move"],
    ]) {
      const submenu = $(submenuId);
      const toggle = $(toggleId);
      if (submenu) submenu.hidden = true;
      if (toggle) toggle.setAttribute("aria-expanded", "false");
    }
  };

  const setSourceSubmenu = (kind, open) => {
    const submenuId =
      kind === "folders" ? "feed-source-menu-folders" : "feed-source-menu-channels";
    const toggleId =
      kind === "folders" ? "feed-source-menu-move" : "feed-source-menu-add";
    const otherSubmenuId =
      kind === "folders" ? "feed-source-menu-channels" : "feed-source-menu-folders";
    const otherToggleId =
      kind === "folders" ? "feed-source-menu-add" : "feed-source-menu-move";
    const submenu = $(submenuId);
    const toggle = $(toggleId);
    if (!submenu || !toggle) return;
    if (open) {
      const otherSubmenu = $(otherSubmenuId);
      const otherToggle = $(otherToggleId);
      if (otherSubmenu) otherSubmenu.hidden = true;
      if (otherToggle) otherToggle.setAttribute("aria-expanded", "false");
    }
    submenu.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    if (open) fitSourceMenu();
  };

  const expandFolderAncestors = (folderId) => {
    let current = state.folders.find((folder) => folder.id === folderId);
    let changed = false;
    const seen = new Set();
    while (current && !seen.has(current.id)) {
      seen.add(current.id);
      if (state.collapsedFolders.delete(current.id)) changed = true;
      current = current.parent_id
        ? state.folders.find((folder) => folder.id === current.parent_id)
        : null;
    }
    if (changed) saveCollapsedFolders();
  };

  const moveSourceToFolder = async (source, folder = null) => {
    closeSourceMenu({ restoreFocus: false });
    try {
      await api("PATCH", `/api/v1/sources/${encodeURIComponent(source.id)}`, {
        folder_id: folder?.id || "",
      });
      if (folder) expandFolderAncestors(folder.id);
      await loadSources();
      showToast(
        folder
          ? `Moved ${source.name} to ${folder.name}`
          : `Moved ${source.name} to the top level`
      );
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const renderSourceMenuFolders = (source) => {
    const container = $("feed-source-menu-folders");
    if (!container) return;
    const root = document.createElement("button");
    root.type = "button";
    root.className = "feed-source-menu-item feed-source-submenu-item";
    root.setAttribute("role", "menuitem");
    const rootLabel = document.createElement("span");
    rootLabel.textContent = "Top level";
    root.append(rootLabel);
    const atRoot =
      !source.folder_id || !state.folders.some((folder) => folder.id === source.folder_id);
    root.disabled = atRoot;
    if (atRoot) {
      const note = document.createElement("span");
      note.className = "feed-source-submenu-note";
      note.textContent = "current";
      root.append(note);
    } else {
      root.addEventListener("click", () => moveSourceToFolder(source));
    }
    const rows = folderOptionRows().map((folder) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "feed-source-menu-item feed-source-submenu-item";
      button.setAttribute("role", "menuitem");
      const label = document.createElement("span");
      label.textContent = folder.label;
      button.append(label);
      if (folder.id === source.folder_id) {
        button.disabled = true;
        const note = document.createElement("span");
        note.className = "feed-source-submenu-note";
        note.textContent = "current";
        button.append(note);
      } else {
        button.addEventListener("click", () =>
          moveSourceToFolder(source, { id: folder.id, name: folder.name })
        );
      }
      return button;
    });
    if (!rows.length) {
      const empty = document.createElement("p");
      empty.className = "feed-source-submenu-empty";
      empty.textContent = "No folders yet. Use Sources + to create one.";
      container.replaceChildren(root, empty);
      return;
    }
    container.replaceChildren(root, ...rows);
  };

  const renderSourceMenuChannels = (source) => {
    const container = $("feed-source-menu-channels");
    if (!container) return;
    const channels = state.channels.filter((channel) => !channel.builtin);
    if (!channels.length) {
      const empty = document.createElement("p");
      empty.className = "feed-source-submenu-empty";
      empty.textContent = "No custom channels yet.";
      container.replaceChildren(empty);
      return;
    }
    container.replaceChildren(
      ...channels.map((channel) => {
        const sourceIds = channel.source_ids || [];
        const allSources = !channel.filter?.explicit_sources;
        const included = allSources || sourceIds.includes(source.id);
        const button = document.createElement("button");
        button.type = "button";
        button.className = "feed-source-menu-item feed-source-submenu-item";
        button.setAttribute("role", "menuitem");
        button.disabled = included;
        const label = document.createElement("span");
        label.textContent = channel.name;
        button.append(label);
        const notes = [];
        if (allSources) notes.push("all sources");
        else if (included) notes.push("added");
        if (channel.hidden) notes.push("hidden");
        if (notes.length) {
          const note = document.createElement("span");
          note.className = "feed-source-submenu-note";
          note.textContent = notes.join(" · ");
          button.append(note);
        }
        if (!included) {
          button.addEventListener("click", () => addSourceToChannel(source, channel));
        }
        return button;
      })
    );
  };

  const closeFolderMenu = ({ restoreFocus = true } = {}) => {
    const menu = $("feed-folder-menu");
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    state.folderMenuId = null;
    if (restoreFocus && state.folderMenuReturnFocus?.isConnected) {
      state.folderMenuReturnFocus.focus();
    }
    state.folderMenuReturnFocus = null;
  };

  const openFolderMenu = (folder, x, y, returnFocus = document.activeElement) => {
    closeAddMenu();
    closeSourceMenu({ restoreFocus: false });
    closeChannelMenu({ restoreFocus: false });
    closeItemMenu({ restoreFocus: false });
    const menu = $("feed-folder-menu");
    if (!menu) return;
    state.folderMenuId = folder.id;
    state.folderMenuReturnFocus = returnFocus;
    setText("feed-folder-menu-name", folder.name);
    const hidden = $("feed-folder-menu-hidden");
    if (hidden) hidden.textContent = folder.hidden ? "Unhide folder" : "Hide folder";
    menu.hidden = false;
    menu.style.left = `${x}px`;
    menu.style.top = `${y}px`;
    fitPopup(menu);
    $("feed-folder-menu-rename")?.focus();
  };

  const closeChannelMenu = ({ restoreFocus = true } = {}) => {
    const menu = $("feed-channel-menu");
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    state.channelMenuId = null;
    if (restoreFocus && state.channelMenuReturnFocus?.isConnected) {
      state.channelMenuReturnFocus.focus();
    }
    state.channelMenuReturnFocus = null;
  };

  const openChannelMenu = (channel, x, y, returnFocus = document.activeElement) => {
    closeAddMenu();
    closeSourceMenu({ restoreFocus: false });
    closeItemMenu({ restoreFocus: false });
    closeFolderMenu({ restoreFocus: false });
    const menu = $("feed-channel-menu");
    if (!menu) return;
    state.channelMenuId = channel.id;
    state.channelMenuReturnFocus = returnFocus;
    setText("feed-channel-menu-name", channel.name);
    menu.hidden = false;
    menu.style.left = `${x}px`;
    menu.style.top = `${y}px`;
    fitPopup(menu);
    $("feed-channel-menu-configure")?.focus();
  };

  const itemById = (id) =>
    state.items.find((entry) => entry.id === id) ||
    (state.selected?.id === id ? state.selected : null);

  const closeItemMenu = ({ restoreFocus = true } = {}) => {
    const menu = $("feed-item-menu");
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    state.itemMenuId = null;
    if (restoreFocus && state.itemMenuReturnFocus?.isConnected) {
      state.itemMenuReturnFocus.focus();
    }
    state.itemMenuReturnFocus = null;
  };

  const openItemMenu = (item, x, y, returnFocus = document.activeElement) => {
    closeAddMenu();
    closeSourceMenu({ restoreFocus: false });
    closeChannelMenu({ restoreFocus: false });
    closeFolderMenu({ restoreFocus: false });
    const menu = $("feed-item-menu");
    if (!menu || !item) return;
    state.itemMenuId = item.id;
    state.itemMenuReturnFocus = returnFocus;
    setText("feed-item-menu-name", item.title);
    const save = $("feed-item-menu-save");
    if (save) save.textContent = item.state?.saved ? "Unsave" : "Save";
    const reader = $("feed-item-menu-reader");
    if (reader) {
      reader.textContent =
        state.selected?.id === item.id && state.readerMode ? "Feed view" : "Reader mode";
      reader.disabled = !safeLink(item.url);
    }
    const open = $("feed-item-menu-open");
    if (open) open.disabled = !safeLink(item.url);
    menu.hidden = false;
    menu.style.left = `${x}px`;
    menu.style.top = `${y}px`;
    fitPopup(menu);
    save?.focus();
  };

  const openSourceMenu = (source, x, y, returnFocus = document.activeElement) => {
    closeAddMenu();
    closeChannelMenu({ restoreFocus: false });
    closeItemMenu({ restoreFocus: false });
    closeFolderMenu({ restoreFocus: false });
    const menu = $("feed-source-menu");
    const name = $("feed-source-menu-name");
    if (!menu) return;
    state.sourceMenuId = source.id;
    state.sourceMenuReturnFocus = returnFocus;
    if (name) name.textContent = source.name;
    const toggleEnabled = $("feed-source-menu-enabled");
    if (toggleEnabled) {
      toggleEnabled.textContent = source.enabled ? "Pause refresh" : "Resume refresh";
      toggleEnabled.title = source.enabled
        ? "Stop scheduled refresh; manual refresh still works"
        : "Resume scheduled refresh";
    }
    const older = $("feed-source-menu-older");
    if (older) older.hidden = !sourceSupportsOlder(source);
    renderSourceMenuChannels(source);
    renderSourceMenuFolders(source);
    closeSourceSubmenus();
    menu.hidden = false;
    menu.style.left = `${x}px`;
    menu.style.top = `${y}px`;
    fitSourceMenu();
    $("feed-source-menu-edit")?.focus();
  };

  const refreshSourceOnly = async (source) => {
    closeSourceMenu({ restoreFocus: false });
    const row = document.querySelector(
      `.feed-source-row[data-source="${source.id}"]`
    );
    if (row) row.setAttribute("aria-busy", "true");
    showToast(`Refreshing ${source.name}…`);
    try {
      await api("POST", `/api/v1/sources/${encodeURIComponent(source.id)}/refresh`);
      await new Promise((resolve) => window.setTimeout(resolve, 1400));
      await Promise.all([
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
      showToast(`${source.name} refreshed`);
    } catch (error) {
      showToast(errorMessage(error), "bad");
    } finally {
      if (row?.isConnected) row.removeAttribute("aria-busy");
    }
  };

  const fetchOlderSource = async (source) => {
    closeSourceMenu({ restoreFocus: false });
    showToast("Fetching older items…");
    try {
      await api("POST", `/api/v1/sources/${encodeURIComponent(source.id)}/backfill`);
      await new Promise((resolve) => window.setTimeout(resolve, 1800));
      await Promise.all([
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
      showToast("Older items requested");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const deleteSource = async (source) => {
    const confirmed = await showConfirm({
      title: "Delete source?",
      message: `Delete “${source.name}” and all of its items? Saved items from this source are deleted too.`,
      confirmLabel: "Delete source",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await api("DELETE", `/api/v1/sources/${encodeURIComponent(source.id)}`);
      if (state.source === source.id) state.source = null;
      if (state.selected) closeReader();
      await Promise.all([
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
      showToast("Source deleted");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const addSourceToChannel = async (source, channel) => {
    closeSourceMenu({ restoreFocus: false });
    const sourceIds = [...new Set([...(channel.source_ids || []), source.id])];
    try {
      await api("PATCH", `/api/v1/channels/${encodeURIComponent(channel.id)}`, {
        source_ids: sourceIds,
      });
      if (state.selected || state.manageOpen) closeReader();
      state.search = "";
      const search = $("feed-search");
      if (search) search.value = "";
      const reveal = !channel.hidden || state.showHiddenSources;
      if (reveal) {
        state.channel = channel.id;
        state.source = null;
        updateHeader();
      }
      await Promise.all([loadChannels(), loadStatus()]);
      if (reveal) await loadItems({ reset: true });
      showToast(
        reveal
          ? `Added ${source.name} to ${channel.name}`
          : `Added ${source.name} to ${channel.name} (hidden channel)`
      );
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const folderPath = (folderId) => {
    const names = [];
    const seen = new Set();
    let current = state.folders.find((folder) => folder.id === folderId);
    while (current && !seen.has(current.id)) {
      seen.add(current.id);
      names.unshift(current.name);
      current = current.parent_id
        ? state.folders.find((folder) => folder.id === current.parent_id)
        : null;
    }
    return names.join(" / ");
  };

  const folderSourceCount = (folderId, sources, seen = new Set()) => {
    if (seen.has(folderId)) return 0;
    seen.add(folderId);
    let count = sources.filter((source) => source.folder_id === folderId).length;
    for (const child of state.folders.filter(
      (folder) => folder.parent_id === folderId
    )) {
      count += folderSourceCount(child.id, sources, seen);
    }
    return count;
  };

  const renderSourceRow = (source) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "feed-source-row";
    button.dataset.source = source.id;
    button.dataset.kind = (source.template || source.kind);
    button.dataset.error = String(Boolean(source.last_error));
    button.dataset.attention = String(Boolean(source.needs_attention));
    button.dataset.hidden = String(Boolean(source.hidden));
    button.dataset.paused = String(!source.enabled);
    button.dataset.active = String(source.id === state.source);

    const dot = document.createElement("span");
    dot.className = "feed-source-dot";
    dot.setAttribute("aria-hidden", "true");

    const name = document.createElement("span");
    name.className = "feed-source-name";
    name.textContent = source.name;
    const stateNotes = [];
    if (source.hidden) stateNotes.push("hidden");
    if (!source.enabled) stateNotes.push("refresh paused");
    name.title =
      source.last_error ||
      (stateNotes.length ? `${source.name} (${stateNotes.join(", ")})` : source.name);

    const count = document.createElement("span");
    count.className = "feed-source-count";
    count.textContent = fmtNumber(source.item_count);

    button.append(dot, name);
    if (!source.enabled) {
      const paused = document.createElement("span");
      paused.className = "feed-source-hidden";
      paused.textContent = "paused";
      button.append(paused);
    }
    if (source.needs_attention) {
      const attention = document.createElement("span");
      attention.className = "feed-attention";
      attention.textContent = "!";
      attention.title = source.last_error || "Needs attention";
      button.append(attention);
    }
    button.append(count);
    button.setAttribute("aria-haspopup", "menu");
    let pressTimer = null;
    let pressOrigin = null;
    let longPressed = false;
    const cancelPress = () => {
      window.clearTimeout(pressTimer);
      pressTimer = null;
      pressOrigin = null;
    };
    button.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      openSourceMenu(source, event.clientX, event.clientY, button);
    });
    button.addEventListener("pointerdown", (event) => {
      if (event.pointerType !== "touch") return;
      cancelPress();
      longPressed = false;
      pressOrigin = { x: event.clientX, y: event.clientY };
      pressTimer = window.setTimeout(() => {
        longPressed = true;
        openSourceMenu(source, event.clientX, event.clientY, button);
        try {
          navigator.vibrate?.(10);
        } catch {
          // Vibration is optional in sandboxed frames.
        }
        cancelPress();
      }, 550);
    });
    button.addEventListener("pointermove", (event) => {
      if (!pressOrigin) return;
      if (
        Math.abs(event.clientX - pressOrigin.x) > 10 ||
        Math.abs(event.clientY - pressOrigin.y) > 10
      ) {
        cancelPress();
      }
    });
    button.addEventListener("pointerup", cancelPress);
    button.addEventListener("pointercancel", cancelPress);
    button.addEventListener("keydown", (event) => {
      if (
        event.key === "ContextMenu" ||
        (event.shiftKey && event.key === "F10")
      ) {
        event.preventDefault();
        const rect = button.getBoundingClientRect();
        openSourceMenu(source, rect.left, rect.bottom + 4, button);
      }
    });
    button.addEventListener("click", (event) => {
      if (longPressed) {
        longPressed = false;
        event.preventDefault();
        return;
      }
      if (state.selected || state.manageOpen) closeReader();
      state.source = state.source === source.id ? null : source.id;
      state.channel = "all";
      state.channelViewId = null;
      state.search = "";
      const search = $("feed-search");
      if (search) search.value = "";
      updateHeader();
      closeRail();
      loadItems({ reset: true });
    });
    return button;
  };

  const renderSources = () => {
    const list = $("feed-source-list");
    if (!list) return;
    if (!state.sources.length && !state.folders.length) {
      const empty = document.createElement("p");
      empty.className = "small muted feed-rail-empty";
      empty.textContent = "No sources yet.";
      list.replaceChildren(empty);
      return;
    }
    const knownFolders = new Set(state.folders.map((folder) => folder.id));
    const visibleSources = state.sources.filter(
      (source) => !source.hidden || state.showHiddenSources
    );
    if (!visibleSources.length && !state.folders.length) {
      const empty = document.createElement("p");
      empty.className = "small muted feed-rail-empty";
      empty.textContent =
        "All sources are hidden. Open Sources → Hidden items to show them.";
      list.replaceChildren(empty);
      return;
    }

    const buildFolders = (parentId, depth) => {
      const folders = state.folders
        .filter((folder) => (folder.parent_id || null) === parentId)
        .sort((left, right) => left.name.localeCompare(right.name));
      return folders.flatMap((folder) => {
        if (folder.hidden && !state.showHiddenSources) return [];
        const visibleCount = folderSourceCount(folder.id, visibleSources);
        const totalCount = folderSourceCount(folder.id, state.sources);
        // A folder whose sources are all hidden disappears with them; truly
        // empty folders stay visible so they can still be used as targets.
        if (totalCount > 0 && visibleCount === 0) return [];
        const collapsed = state.collapsedFolders.has(folder.id);
        const button = document.createElement("button");
        button.type = "button";
        button.className = "feed-folder-row";
        button.dataset.folder = folder.id;
        button.dataset.depth = String(depth);
        button.dataset.hidden = String(Boolean(folder.hidden));
        button.setAttribute("aria-expanded", String(!collapsed));

        const chevron = document.createElement("span");
        chevron.className = "feed-folder-chevron";
        chevron.textContent = "›";
        chevron.setAttribute("aria-hidden", "true");
        const name = document.createElement("span");
        name.className = "feed-folder-name";
        name.textContent = folder.name;
        button.append(chevron, name);
        const count = document.createElement("span");
        count.className = "feed-folder-count";
        count.textContent = fmtNumber(visibleCount);
        button.append(count);
        button.setAttribute("aria-haspopup", "menu");
        let folderLongPressed = false;
        let folderPressTimer = null;
        let folderPressOrigin = null;
        const cancelFolderPress = () => {
          window.clearTimeout(folderPressTimer);
          folderPressTimer = null;
          folderPressOrigin = null;
        };
        button.addEventListener("contextmenu", (event) => {
          event.preventDefault();
          openFolderMenu(folder, event.clientX, event.clientY, button);
        });
        button.addEventListener("pointerdown", (event) => {
          if (event.pointerType !== "touch") return;
          cancelFolderPress();
          folderLongPressed = false;
          folderPressOrigin = { x: event.clientX, y: event.clientY };
          folderPressTimer = window.setTimeout(() => {
            folderLongPressed = true;
            openFolderMenu(folder, event.clientX, event.clientY, button);
            try {
              navigator.vibrate?.(10);
            } catch {
              // Vibration is optional in sandboxed frames.
            }
            cancelFolderPress();
          }, 550);
        });
        button.addEventListener("pointermove", (event) => {
          if (!folderPressOrigin) return;
          if (
            Math.abs(event.clientX - folderPressOrigin.x) > 10 ||
            Math.abs(event.clientY - folderPressOrigin.y) > 10
          ) {
            cancelFolderPress();
          }
        });
        button.addEventListener("pointerup", cancelFolderPress);
        button.addEventListener("pointercancel", cancelFolderPress);
        button.addEventListener("keydown", (event) => {
          if (
            event.key === "ContextMenu" ||
            (event.shiftKey && event.key === "F10")
          ) {
            event.preventDefault();
            const rect = button.getBoundingClientRect();
            openFolderMenu(folder, rect.left, rect.bottom + 4, button);
          }
        });
        button.addEventListener("click", (event) => {
          if (folderLongPressed) {
            folderLongPressed = false;
            event.preventDefault();
            return;
          }
          if (state.collapsedFolders.has(folder.id)) {
            state.collapsedFolders.delete(folder.id);
          } else {
            state.collapsedFolders.add(folder.id);
          }
          saveCollapsedFolders();
          renderSources();
        });

        const children = document.createElement("div");
        children.className = "feed-folder-children";
        children.hidden = collapsed;
        children.append(
          ...visibleSources
            .filter((source) => source.folder_id === folder.id)
            .map(renderSourceRow),
          ...buildFolders(folder.id, depth + 1)
        );
        return [button, children];
      });
    };

    list.replaceChildren(
      ...buildFolders(null, 0),
      ...visibleSources
        .filter(
          (source) => !source.folder_id || !knownFolders.has(source.folder_id)
        )
        .map(renderSourceRow)
    );
  };

  const updateLoadMoreVisibility = () => {
    const list = $("feed-list");
    const more = $("feed-load-more");
    if (!list || !more) return;
    const activeChannel = channelMeta();
    const needsSetup =
      activeChannel?.filter?.explicit_sources &&
      !activeChannel?.source_ids?.length;
    const canFetch =
      state.channel !== "saved" &&
      !needsSetup &&
      (Boolean(state.source) || state.sources.length > 0);
    if (!state.items.length) {
      more.hidden = !canFetch;
      more.disabled = false;
      more.textContent = "Load more";
      return;
    }
    if (!state.cursor && !canFetch) {
      more.hidden = true;
      return;
    }
    const nearBottom =
      list.scrollHeight <= list.clientHeight + 4 ||
      list.scrollTop + list.clientHeight >= list.scrollHeight - 120;
    more.hidden = !nearBottom;
    if (!more.hidden) {
      more.disabled = false;
      more.textContent = "Load more";
    }
  };

  const renderList = () => {
    const list = $("feed-list");
    const empty = $("feed-empty");
    if (!list) return;
    list.replaceChildren();

    if (!state.items.length) {
      empty.hidden = false;
      const selectedSource = state.source
        ? state.sources.find((source) => source.id === state.source)
        : null;
      if (!state.sources.length) {
        setText("feed-empty-eyebrow", "Get started");
        setText("feed-empty-title", "Add your first source");
        setText(
          "feed-empty-text",
          "Feed reads public APIs and RSS feeds, keeps everything in one local SQLite file, and never asks for an account."
        );
      } else if (selectedSource?.hidden && !state.showHiddenSources) {
        setText("feed-empty-eyebrow", "Hidden source");
        setText("feed-empty-title", selectedSource.name);
        setText(
          "feed-empty-text",
          "This source is hidden, so its items are excluded everywhere. Unhide it from Sources → Edit source, or enable Show hidden sources, channels, and their items in the Hidden items section."
        );
      } else if (
        channelMeta()?.filter?.explicit_sources &&
        !channelMeta()?.source_ids?.length
      ) {
        setText("feed-empty-eyebrow", "Channel setup");
        setText("feed-empty-title", "No sources selected");
        setText(
          "feed-empty-text",
          "This channel's selected sources were removed or none were chosen. Edit the channel to pick sources, or check All enabled sources."
        );
      } else if (activeChannelView()) {
        const view = activeChannelView();
        setText("feed-empty-eyebrow", "Filtered view");
        setText("feed-empty-title", view.name);
        setText(
          "feed-empty-text",
          "No items match this view. Turn it off to see the whole channel."
        );
      } else if (state.search) {
        setText("feed-empty-eyebrow", "Search");
        setText("feed-empty-title", "No matching items");
        setText("feed-empty-text", "Try a different word, or clear the search to see the full channel.");
      } else {
        setText("feed-empty-eyebrow", "All clear");
        setText("feed-empty-title", "Nothing here yet");
        setText(
          "feed-empty-text",
          "New items will appear as sources refresh. Use Load more to check the sources behind this view now."
        );
      }
      const activeChannel = channelMeta();
      const customChannel = Boolean(activeChannel && !activeChannel.builtin);
      const needsChannelSetup =
        activeChannel?.filter?.explicit_sources && !activeChannel?.source_ids?.length;
      const hiddenSource = Boolean(selectedSource?.hidden);
      const editChannel = $("feed-empty-edit-channel");
      if (editChannel) {
        editChannel.hidden = !customChannel;
        editChannel.textContent = "Configure channel";
      }
      const addSource = $("feed-empty-add");
      if (addSource) {
        addSource.hidden =
          hiddenSource ||
          Boolean(customChannel && !activeChannel?.filter?.explicit_sources);
        addSource.textContent = customChannel ? "Add sources" : "Add source";
      }
      const manage = $("feed-empty-manage");
      if (manage) manage.hidden = customChannel;
      list.hidden = true;
      updateLoadMoreVisibility();
      setText("feed-list-note", "");
      return;
    }

    empty.hidden = true;
    list.hidden = false;

    const showThumbnails = Boolean(state.meta?.features?.thumbnails);
    const nodes = state.items.map((item, index) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "feed-item";
      button.dataset.id = item.id;
      if (index === state.activeIndex) button.classList.add("is-active");

      const body = document.createElement("div");
      body.className = "feed-item-body";

      const head = document.createElement("div");
      head.className = "feed-item-head";
      const source = document.createElement("span");
      source.className = "feed-item-source";
      const dot = document.createElement("span");
      dot.className = "feed-source-dot";
      dot.dataset.kind = item.source_kind;
      dot.setAttribute("aria-hidden", "true");
      const sourceName = document.createElement("span");
      sourceName.textContent = item.source_name;
      source.append(dot, sourceName);
      head.append(source);

      const time = document.createElement("span");
      time.className = "feed-item-time";
      time.textContent = fmtRelative(item.published_at || item.fetched_at);
      head.append(time);

      const title = document.createElement("h2");
      title.className = "feed-item-title";
      title.textContent = item.title;

      body.append(head, title);
      const hasWarning = Boolean(item.content_warning);
      if (hasWarning) {
        const hidden = document.createElement("p");
        hidden.className = "small muted";
        hidden.textContent = "Content warning — open to view";
        body.append(hidden);
      } else if (item.snippet && item.snippet !== item.title) {
        const snippet = document.createElement("p");
        snippet.className = "feed-item-snippet";
        snippet.textContent = item.snippet;
        body.append(snippet);
      }

      const foot = document.createElement("div");
      foot.className = "feed-item-foot";
      (item.tags || []).slice(0, 2).forEach((tag) => {
        const chip = document.createElement("span");
        chip.className = "feed-item-tag";
        chip.textContent = tag;
        foot.append(chip);
      });
      const stats = [];
      if (Number(item.score) > 0) stats.push(`${fmtNumber(item.score)} pts`);
      if (Number(item.comments) > 0) stats.push(`${fmtNumber(item.comments)} comments`);
      if (item.content_warning) {
        const warning = document.createElement("span");
        warning.className = "feed-item-cw";
        warning.textContent = "CW";
        warning.title = item.content_warning;
        warning.setAttribute("aria-label", `Content warning: ${item.content_warning}`);
        foot.append(warning);
      }
      if (item.state.saved) {
        const saved = document.createElement("span");
        saved.className = "feed-item-saved";
        saved.textContent = "Saved";
        foot.append(saved);
      }
      if (stats.length) {
        const stat = document.createElement("span");
        stat.className = "feed-item-stat";
        stat.textContent = stats.join(" · ");
        foot.append(stat);
      }
      if (foot.childElementCount) body.append(foot);

      const thumbnail = mediaUrl(item.thumbnail);
      if (showThumbnails && thumbnail) {
        const thumb = document.createElement("img");
        const blurred = state.blurSensitiveThumbnails && Boolean(item.sensitive_media);
        thumb.className = blurred
          ? "feed-item-thumb is-blurred"
          : "feed-item-thumb";
        thumb.src = thumbnail;
        thumb.alt = "";
        thumb.loading = index < 8 ? "eager" : "lazy";
        if (blurred) {
          thumb.title = "Sensitive media — click to reveal";
          thumb.addEventListener("click", (event) => {
            if (!thumb.classList.contains("is-blurred")) return;
            event.preventDefault();
            event.stopPropagation();
            thumb.classList.remove("is-blurred");
            thumb.title = "Click to open";
          });
        }
        thumb.addEventListener("error", () => {
          thumb.remove();
          button.classList.remove("has-thumb");
        });
        button.classList.add("has-thumb");
        button.append(thumb, body);
      } else {
        button.append(body);
      }

      let itemLongPressed = false;
      let itemPressTimer = null;
      let itemPressOrigin = null;
      const cancelItemPress = () => {
        window.clearTimeout(itemPressTimer);
        itemPressTimer = null;
        itemPressOrigin = null;
      };
      button.setAttribute("aria-haspopup", "menu");
      button.addEventListener("contextmenu", (event) => {
        event.preventDefault();
        openItemMenu(item, event.clientX, event.clientY, button);
      });
      button.addEventListener("pointerdown", (event) => {
        if (event.pointerType !== "touch") return;
        cancelItemPress();
        itemLongPressed = false;
        itemPressOrigin = { x: event.clientX, y: event.clientY };
        itemPressTimer = window.setTimeout(() => {
          itemLongPressed = true;
          openItemMenu(item, event.clientX, event.clientY, button);
          try {
            navigator.vibrate?.(10);
          } catch {
            // Vibration is optional in sandboxed frames.
          }
          cancelItemPress();
        }, 550);
      });
      button.addEventListener("pointermove", (event) => {
        if (!itemPressOrigin) return;
        if (
          Math.abs(event.clientX - itemPressOrigin.x) > 10 ||
          Math.abs(event.clientY - itemPressOrigin.y) > 10
        ) {
          cancelItemPress();
        }
      });
      button.addEventListener("pointerup", cancelItemPress);
      button.addEventListener("pointercancel", cancelItemPress);
      button.addEventListener("keydown", (event) => {
        if (
          event.key === "ContextMenu" ||
          (event.shiftKey && event.key === "F10")
        ) {
          event.preventDefault();
          const rect = button.getBoundingClientRect();
          openItemMenu(item, rect.left, rect.bottom + 4, button);
        }
      });
      button.addEventListener("click", (event) => {
        if (itemLongPressed) {
          itemLongPressed = false;
          event.preventDefault();
          return;
        }
        openItem(item.id, { summary: item });
      });
      return button;
    });

    list.replaceChildren(...nodes);
    list.hidden = false;
    updateLoadMoreVisibility();
    setText("feed-list-note", `${state.items.length} items`);

    const impressions = state.items
      .map((item) => item.id)
      .filter((id) => !state.impressionIds.has(id))
      .slice(0, 100);
    if (impressions.length) {
      impressions.forEach((id) => state.impressionIds.add(id));
      api("POST", "/api/v1/impressions", { ids: impressions, surface: "list" }).catch(() => {});
    }
  };

  const loadItems = async ({ reset = false, append = false } = {}) => {
    const token = ++state.loadToken;
    await loadMediaPrefix();
    if (reset) {
      state.openToken += 1;
      state.items = [];
      state.cursor = null;
      state.activeIndex = -1;
    }
    state.loading = true;
    const list = $("feed-list");
    const appendStart = append && list ? list.scrollHeight : 0;
    if (list) list.setAttribute("aria-busy", "true");
    const empty = $("feed-empty");
    if (reset && empty) empty.hidden = true;
    if (reset) {
      const more = $("feed-load-more");
      if (more) more.hidden = true;
    }

    const params = new URLSearchParams();
    params.set("channel", state.channel);
    params.set("state", "all");
    params.set("sort", "new");
    params.set("limit", "30");
    if (state.source) params.set("source", state.source);
    if (state.search) params.set("q", state.search);
    if (state.channelViewId) params.set("view", state.channelViewId);
    if (state.showHiddenSources) params.set("include_hidden_sources", "true");
    if (append && state.cursor) params.set("cursor", state.cursor);

    try {
      const payload = await api("GET", `/api/v1/items?${params.toString()}`);
      if (token !== state.loadToken) return;
      if (append) {
        state.items = state.items.concat(payload.items || []);
      } else {
        state.items = payload.items || [];
      }
      state.cursor = payload.next_cursor || null;
      state.counts = payload.counts || { unread: 0, total: 0 };
      clearError();
      renderList();
      updateHeader();
      updateCounts();
      if (reset && list && !prefersReducedMotion) list.scrollTop = 0;
      else if (append && list) {
        list.scrollTop = Math.max(0, appendStart - 12);
        updateLoadMoreVisibility();
      }
    } catch (error) {
      if (token !== state.loadToken) return;
      showError(error);
      if (reset) {
        state.items = [];
        renderList();
      }
    } finally {
      if (token === state.loadToken) {
        state.loading = false;
        if (list) list.setAttribute("aria-busy", "false");
      }
    }
  };

  const fetchMoreFromSources = async () => {
    const button = $("feed-load-more");
    if (!button || state.loading) return;
    button.disabled = true;
    button.textContent = "Fetching…";
    try {
      const payload = await api("POST", "/api/v1/items/fetch-more", {
        channel: state.channel,
        source: state.source || undefined,
        view: state.channelViewId || undefined,
        q: state.search || undefined,
        include_hidden_sources: state.showHiddenSources || undefined,
      });
      const attempted = Number(payload.attempted || 0);
      const found = Number(payload.new || 0);
      const errors = Array.isArray(payload.errors) ? payload.errors : [];
      const returned = Array.isArray(payload.items) ? payload.items : [];
      const known = new Set(state.items.map((item) => item.id));
      const fresh = returned.filter((item) => !known.has(item.id));
      const notes = (Array.isArray(payload.sources) ? payload.sources : [])
        .map((source) => source.note)
        .filter(Boolean);
      if (!attempted) {
        showToast("No sources match this channel to fetch.");
      } else if (fresh.length) {
        const list = $("feed-list");
        const boundary = list?.scrollHeight ?? 0;
        state.items = state.items.concat(fresh);
        if (payload.counts) {
          state.counts = payload.counts;
        } else {
          state.counts.total = (state.counts.total || 0) + fresh.length;
          state.counts.unread = (state.counts.unread || 0) + fresh.length;
        }
        const active = channelMeta();
        if (active) {
          active.total_count = state.counts.total;
          active.unread_count = state.counts.unread;
        }
        for (const result of Array.isArray(payload.sources)
          ? payload.sources
          : []) {
          const source = state.sources.find((entry) => entry.id === result.id);
          if (source && result.new) {
            source.item_count = (source.item_count || 0) + result.new;
            updateSourceCount(source.id);
          }
        }
        renderList();
        if (list) list.scrollTop = Math.max(0, boundary - 12);
        updateLoadMoreVisibility();
        updateHeader();
        updateCounts();
        loadChannels().catch(() => {});
        const suffix = errors.length
          ? ` (${fmtNumber(errors.length)} source${
              errors.length === 1 ? "" : "s"
            } failed)`
          : "";
        showToast(
          `Loaded ${fmtNumber(fresh.length)} more item${
            fresh.length === 1 ? "" : "s"
          }${suffix}`
        );
      } else if (found > 0) {
        showToast(
          `Fetched ${fmtNumber(found)} new item${
            found === 1 ? "" : "s"
          }, but none match this view yet.`
        );
      } else if (errors.length) {
        showToast(
          `Checked ${fmtNumber(attempted)} source${
            attempted === 1 ? "" : "s"
          }; ${fmtNumber(errors.length)} failed.`,
          "bad"
        );
      } else if (notes.length) {
        showToast(notes[0]);
      } else {
        showToast(
          `Checked ${fmtNumber(attempted)} source${
            attempted === 1 ? "" : "s"
          }; no new items yet.`
        );
      }
    } catch (error) {
      showToast(errorMessage(error), "bad");
    } finally {
      button.disabled = false;
      button.textContent = "Load more";
    }
  };

  const updateSourceCount = (sourceId) => {
    const source = state.sources.find((entry) => entry.id === sourceId);
    const row = document.querySelector(`.feed-source-row[data-source="${sourceId}"]`);
    const count = row?.querySelector(".feed-source-count");
    if (source && count) count.textContent = fmtNumber(source.item_count);
  };

  const adjustSavedCount = (delta) => {
    if (!delta) return;
    const savedChannel = channelMeta("saved");
    if (savedChannel) {
      savedChannel.total_count = Math.max(0, (savedChannel.total_count || 0) + delta);
    }
    if (state.status?.storage) {
      state.status.storage.saved = Math.max(
        0,
        (state.status.storage.saved || 0) + delta
      );
    }
  };

  const adjustRemovedCounts = (item) => {
    if (!item) return;
    state.counts.total = Math.max(0, (state.counts.total || 0) - 1);
    const active = channelMeta();
    if (active) {
      active.total_count = Math.max(0, (active.total_count || 0) - 1);
    }
    if (item.state?.saved && active?.id !== "saved") {
      const savedChannel = channelMeta("saved");
      if (savedChannel) {
        savedChannel.total_count = Math.max(0, (savedChannel.total_count || 0) - 1);
      }
    }
    const source = state.sources.find((entry) => entry.id === item.source_id);
    if (source) {
      source.item_count = Math.max(0, (source.item_count || 0) - 1);
      updateSourceCount(source.id);
    }
  };

  const updateItemInPlace = (id, patch) => {
    const item = state.items.find((entry) => entry.id === id) || state.selected;
    const before = item?.state ? { ...item.state } : null;
    if (item) {
      item.state = { ...item.state, ...patch };
    }
    if (state.selected?.id === id) {
      state.selected.state = { ...state.selected.state, ...patch };
    }
    if (before && patch.saved !== undefined && patch.saved !== before.saved) {
      adjustSavedCount(patch.saved ? 1 : -1);
    }
    renderList();
    updateHeader();
    updateCounts();
    window.clearTimeout(state.statusTimer);
    state.statusTimer = window.setTimeout(loadStatus, 250);
  };

  const setState = async (id, patch) => {
    try {
      const payload = await api("POST", `/api/v1/items/${encodeURIComponent(id)}/state`, patch);
      if (payload?.state) updateItemInPlace(id, payload.state);
      return payload?.state;
    } catch (error) {
      showToast(errorMessage(error), "bad");
      return null;
    }
  };

  const markRead = (id, read) => {
    window.clearTimeout(state.readTimer);
    state.readTimer = null;
    return setState(id, { read });
  };
  const toggleSaved = (id) => {
    const item = state.items.find((entry) => entry.id === id) || state.selected;
    const next = !item?.state?.saved;
    setState(id, { saved: next }).then((result) => {
      if (result) {
        api("POST", `/api/v1/items/${encodeURIComponent(id)}/interactions`, {
          kind: next ? "save" : "unsave",
          surface: "reader",
        }).catch(() => {});
        if (state.channel === "saved" && !next) {
          state.items = state.items.filter((entry) => entry.id !== id);
          state.counts.total = Math.max(0, (state.counts.total || 0) - 1);
          if (state.selected?.id === id) closeReader();
          renderList();
          updateCounts();
        }
        showToast(next ? "Saved" : "Removed from saved");
      }
    });
  };
  const recordInteraction = (id, kind, surface = "reader") =>
    api("POST", `/api/v1/items/${encodeURIComponent(id)}/interactions`, {
      kind,
      surface,
    }).catch(() => {});

  const hideItem = async (id) => {
    const item = state.items.find((entry) => entry.id === id) || state.selected;
    const result = await setState(id, { hidden: true });
    if (result) {
      recordInteraction(id, "hide");
      state.items = state.items.filter((entry) => entry.id !== id);
      if (state.selected?.id === id) closeReader();
      adjustRemovedCounts(item);
      renderList();
      updateCounts();
      showToast("Hidden", "ok", {
        label: "Undo",
        run: async () => {
          const restored = await setState(id, { hidden: false });
          if (restored) {
            recordInteraction(id, "unhide");
            await loadItems({ reset: true });
            showToast("Item restored");
          }
        },
      });
    }
  };

  const setReaderPane = (pane) => {
    const itemPane = $("feed-item-pane");
    const managePane = $("feed-manage-pane");
    if (itemPane) itemPane.hidden = pane !== "item";
    if (managePane) managePane.hidden = pane !== "manage";
    $("feed-reader")?.setAttribute(
      "aria-label",
      pane === "manage" ? "Sources and data" : "Reader"
    );
  };

  const openReaderPane = (pane) => {
    setReaderPane(pane);
    const reader = $("feed-reader");
    if (reader) {
      reader.hidden = false;
      reader.scrollTop = 0;
    }
    const app = $("feed-app");
    if (app) app.dataset.reader = "open";
  };

  const openExternalItem = (item) => {
    const href = safeLink(item.url);
    if (!href || !openExternalUrl(href)) return false;
    if (state.selected || state.manageOpen) closeReader();
    state.activeIndex = state.items.findIndex((entry) => entry.id === item.id);
    renderList();
    recordInteraction(item.id, "open_original", "list");
    const autoReadSeconds = Number(state.meta?.features?.auto_read_seconds ?? 5);
    if (!item.state?.read && autoReadSeconds > 0) markRead(item.id, true);
    closeRail();
    return true;
  };

  const openOriginalItem = (item) => {
    const href = safeLink(item?.url);
    if (!href) {
      if (item) showToast("No external URL for this item", "bad");
      return false;
    }
    openExternalUrl(href);
    recordInteraction(item.id, "open_original", "keyboard");
    const autoReadSeconds = Number(state.meta?.features?.auto_read_seconds ?? 5);
    if (!item.state?.read && autoReadSeconds > 0) markRead(item.id, true);
    return true;
  };

  const openItem = async (id, { forceReader = false, summary = null } = {}) => {
    const token = ++state.openToken;
    window.clearTimeout(state.readTimer);
    const known =
      summary ||
      state.items.find((item) => item.id === id) ||
      (state.selected?.id === id ? state.selected : null);
    if (!forceReader && known?.has_reader_content === false && openExternalItem(known)) {
      return;
    }
    try {
      if (state.selected?.id && state.selected.id !== id) flushDwell();
      const detail = await api("GET", `/api/v1/items/${encodeURIComponent(id)}`);
      if (token !== state.openToken) return;
      if (!forceReader && detail.has_reader_content === false && openExternalItem(detail)) {
        return;
      }
      state.selected = detail;
      state.manageOpen = false;
      state.openedAt = Date.now();
      renderReader(detail);
      loadRelated(detail.id);
      openReaderPane("item");
      $("feed-reader")?.focus();
      state.activeIndex = state.items.findIndex((item) => item.id === id);
      renderList();
      api("POST", `/api/v1/items/${encodeURIComponent(id)}/interactions`, {
        kind: "open",
        surface: "reader",
      }).catch(() => {});
      window.clearTimeout(state.readTimer);
      const autoReadSeconds = Number(state.meta?.features?.auto_read_seconds ?? 5);
      if (!detail.state?.read && autoReadSeconds > 0) {
        state.readTimer = window.setTimeout(() => {
          if (state.selected?.id === id) markRead(id, true);
        }, autoReadSeconds * 1000);
      }
      closeRail();
    } catch (error) {
      if (token === state.openToken) showToast(errorMessage(error), "bad");
    }
  };

  const updateReaderOriginal = () => {
    const button = $("feed-reader-open-original");
    if (!button) return;
    button.hidden = !safeLink(state.selected?.url);
  };

  const clearRelated = () => {
    state.relatedToken += 1;
    const box = $("feed-reader-related");
    const list = $("feed-reader-related-list");
    if (box) {
      box.hidden = true;
      box.open = false;
    }
    if (list) list.replaceChildren();
  };

  const loadRelated = async (id) => {
    const box = $("feed-reader-related");
    const list = $("feed-reader-related-list");
    if (!box || !list) return;
    const token = ++state.relatedToken;
    box.hidden = true;
    box.open = false;
    list.replaceChildren();
    try {
      const payload = await api(
        "GET",
        `/api/v1/items/${encodeURIComponent(id)}/related`
      );
      if (token !== state.relatedToken || state.selected?.id !== id) return;
      const items = Array.isArray(payload?.items) ? payload.items : [];
      if (!items.length) return;
      list.replaceChildren(
        ...items.map((item) => {
          const button = document.createElement("button");
          button.type = "button";
          button.className = "feed-related-row";
          const thumbnail =
            item.thumbnail && state.meta?.features?.remote_images
              ? mediaUrl(item.thumbnail, true)
              : null;
          if (thumbnail) {
            const image = document.createElement("img");
            image.className = "feed-related-thumb";
            image.src = thumbnail;
            image.alt = "";
            image.loading = "lazy";
            button.append(image);
          }
          const text = document.createElement("span");
          text.className = "feed-related-text";
          const title = document.createElement("span");
          title.className = "feed-related-title";
          title.textContent = item.title;
          const meta = document.createElement("span");
          meta.className = "feed-related-meta";
          meta.textContent = [item.source_name, item.published_at ? fmtRelative(item.published_at) : null]
            .filter(Boolean)
            .join(" · ");
          text.append(title, meta);
          button.append(text);
          button.addEventListener("click", () => openItem(item.id, { summary: item }));
          return button;
        })
      );
      box.hidden = false;
    } catch {
      // Related items are optional; keep the reader usable without them.
    }
  };

  const decorateReaderHtml = (host, html, baseHref = null) => {
    host.innerHTML = html;
    host.querySelectorAll("a").forEach((link) => {
      const href = safeLink(resolveLink(link.getAttribute("href"), baseHref));
      if (!href) {
        link.removeAttribute("href");
        return;
      }
      link.href = href;
      link.target = "_blank";
      link.rel = "noopener noreferrer nofollow";
    });
    host.querySelectorAll("img").forEach((image) => {
      const src = mediaUrl(resolveLink(image.getAttribute("src"), baseHref), true);
      if (!src) {
        image.remove();
        return;
      }
      image.src = src;
      image.removeAttribute("srcset");
      image.loading = "lazy";
      image.addEventListener("error", () => image.remove(), { once: true });
    });
    // Only images are proxied. Never leave a browser-direct video/audio/source
    // fetch behind, even when remote images are enabled.
    host.querySelectorAll("video, audio, iframe, object, embed, source").forEach((node) =>
      node.remove()
    );
    if (!state.meta?.features?.remote_images) {
      host.querySelectorAll("img, picture").forEach((node) => node.remove());
    }
  };

  const wrapReaderWarning = (host, warning) => {
    if (!warning) return;
    const details = document.createElement("details");
    details.className = "feed-cw";
    const summary = document.createElement("summary");
    summary.textContent = `Content warning: ${warning}`;
    const panel = document.createElement("div");
    panel.className = "feed-cw-body";
    while (host.firstChild) panel.append(host.firstChild);
    details.append(summary, panel);
    host.append(details);
  };

  const renderReaderMode = (article) => {
    const content = $("feed-reader-content");
    if (!content) return;
    state.readerMode = true;
    updateReaderOriginal();
    content.replaceChildren();
    if (article.content_html) {
      decorateReaderHtml(content, article.content_html, article.url);
    } else if (article.content_text) {
      const body = document.createElement("p");
      body.className = "feed-reader-placeholder";
      body.textContent = article.content_text;
      content.append(body);
    } else {
      const body = document.createElement("p");
      body.className = "feed-reader-placeholder";
      body.textContent = safeLink(article.url)
        ? "No readable body was found. Use Open original page above."
        : "No readable body was found.";
      content.append(body);
    }
    const note = document.createElement("p");
    note.className = "small muted feed-reader-note";
    note.textContent = `Reader mode fetched from ${article.host}. That site saw your IP; remote images still follow the module setting.${
      article.truncated ? " The page was truncated at the 2 MB reader limit." : ""
    }`;
    wrapReaderWarning(content, state.selected?.content_warning);
    content.prepend(note);
    const mediaHost = $("feed-reader-media");
    if (mediaHost) {
      mediaHost.hidden = true;
      mediaHost.classList.remove("feed-reader-media-single");
    }
  };

  const loadReaderMode = async () => {
    if (!state.selected) return;
    const id = state.selected.id;
    try {
      const article = await api(
        "POST",
        `/api/v1/items/${encodeURIComponent(id)}/reader`
      );
      if (state.selected?.id === id) renderReaderMode(article);
    } catch (error) {
      if (state.selected?.id === id) {
        showToast(errorMessage(error), "bad");
      }
    }
  };

  const renderReader = (detail) => {
    const info = $("feed-reader-info");
    if (info) info.open = false;
    updateReaderOriginal();
    setText("feed-reader-source", detail.source_name);
    setText("feed-reader-title", detail.title);
    const meta = [];
    if (detail.author) meta.push(detail.author);
    meta.push(detail.source_name);
    if (detail.published_at) meta.push(fmtDateTime(detail.published_at));
    if (Number(detail.score) > 0) meta.push(`${fmtNumber(detail.score)} points`);
    if (Number(detail.comments) > 0) meta.push(`${fmtNumber(detail.comments)} comments`);
    setText("feed-reader-meta", meta.join(" · "));
    state.readerMode = false;

    const tags = $("feed-reader-tags");
    if (tags) {
      tags.replaceChildren(
        ...(detail.tags || []).map((tag) => {
          const chip = document.createElement("span");
          chip.className = "feed-tag";
          chip.textContent = tag;
          return chip;
        })
      );
    }

    const content = $("feed-reader-content");
    if (!content) return;
    content.replaceChildren();
    if (detail.content_html) {
      decorateReaderHtml(content, detail.content_html, detail.url);
    } else if (detail.content_text) {
      const pre = document.createElement("p");
      pre.className = "feed-reader-placeholder";
      pre.textContent = detail.content_text;
      content.append(pre);
    } else if (detail.snippet) {
      const pre = document.createElement("p");
      pre.className = "feed-reader-placeholder";
      pre.textContent = detail.snippet;
      content.append(pre);
    } else {
      const pre = document.createElement("p");
      pre.className = "feed-reader-placeholder";
      pre.textContent = safeLink(detail.url)
        ? "No readable content was supplied by this source. Use Open original page above."
        : "No readable content was supplied by this source.";
      content.append(pre);
    }

    wrapReaderWarning(content, detail.content_warning);

    const mediaHost = $("feed-reader-media");
    if (mediaHost) {
      const media = Array.isArray(detail.media) ? detail.media : [];
      mediaHost.replaceChildren();
      mediaHost.hidden = media.length === 0;
      mediaHost.classList.toggle("feed-reader-media-single", media.length === 1);
      if (media.length && !state.meta?.features?.remote_images) {
        const note = document.createElement("p");
        note.className = "small muted";
        note.textContent = `${media.length} image${media.length === 1 ? "" : "s"} hidden. Enable remote images in Settings → Modules → Feed to show them.`;
        mediaHost.append(note);
      } else {
        media.forEach((entry) => {
          const src = mediaUrl(entry.url, true);
          if (!src) return;
          const image = document.createElement("img");
          image.src = src;
          image.alt = entry.alt || "";
          image.loading = "lazy";
          if (entry.width) image.width = entry.width;
          if (entry.height) image.height = entry.height;
          mediaHost.append(image);
        });
      }
    }

    if (detail.content_warning) {
      const panel = content.querySelector(".feed-cw-body");
      if (panel && mediaHost) {
        while (mediaHost.firstChild) panel.append(mediaHost.firstChild);
        mediaHost.hidden = true;
      }
    }

    const also = $("feed-reader-also");
    const alsoList = $("feed-reader-also-list");
    if (also && alsoList) {
      const entries = Array.isArray(detail.also_on) ? detail.also_on : [];
      also.hidden = entries.length === 0;
      alsoList.replaceChildren(
        ...entries.map((entry) => {
          const href = safeLink(entry.url);
          if (!href) return null;
          const link = document.createElement("a");
          link.href = href;
          link.target = "_blank";
          link.rel = "noopener noreferrer nofollow";
          link.textContent = `${entry.source_name} · ${entry.title}`;
          return link;
        }).filter(Boolean)
      );
    }
  };

  const flushDwell = () => {
    if (!state.selected || !state.openedAt) return;
    const elapsed = Date.now() - state.openedAt;
    state.openedAt = 0;
    if (elapsed >= 1000) {
      api("POST", `/api/v1/items/${encodeURIComponent(state.selected.id)}/interactions`, {
        kind: "dwell",
        value: elapsed,
        surface: "reader",
      }).catch(() => {});
    }
  };

  const closeReader = () => {
    state.openToken += 1;
    flushDwell();
    window.clearTimeout(state.readTimer);
    const focusId = state.selected?.id;
    const wasManage = state.manageOpen;
    clearRelated();
    const reader = $("feed-reader");
    if (reader) reader.hidden = true;
    const app = $("feed-app");
    if (app) app.dataset.reader = "closed";
    state.selected = null;
    state.manageOpen = false;
    state.activeIndex = focusId
      ? state.items.findIndex((item) => item.id === focusId)
      : -1;
    setReaderPane("item");
    renderList();
    if (wasManage) {
      const returnFocus = state.manageReturnFocus;
      state.manageReturnFocus = null;
      if (returnFocus?.isConnected) returnFocus.focus();
      else $("feed-manage")?.focus();
      return;
    }
    const target = focusId
      ? document.querySelector(`.feed-item[data-id="${focusId}"]`)
      : null;
    (target || document.querySelector(".feed-item"))?.focus();
  };

  const closeRail = () => {
    const app = $("feed-app");
    if (app) app.dataset.rail = "closed";
  };

  const openRail = () => {
    const app = $("feed-app");
    if (app) app.dataset.rail = "open";
  };

  const revealActiveItem = () => {
    document.querySelector(".feed-item.is-active")?.scrollIntoView({ block: "nearest" });
  };

  const moveActive = (delta) => {
    if (!state.items.length) return;
    const currentIndex = state.selected?.id
      ? state.items.findIndex((item) => item.id === state.selected.id)
      : state.activeIndex;
    const nextIndex = Math.max(
      0,
      Math.min(state.items.length - 1, currentIndex + delta)
    );
    state.activeIndex = nextIndex;
    renderList();
    revealActiveItem();
    if (state.selected && nextIndex !== currentIndex) {
      openItem(state.items[nextIndex].id, { forceReader: true }).then(revealActiveItem);
    }
  };

  const selectedOrActive = () => {
    if (state.selected) return state.selected;
    if (state.activeIndex >= 0) return state.items[state.activeIndex];
    return null;
  };

  const toggleReader = () => {
    if (state.selected) {
      closeReader();
      return;
    }
    const item = selectedOrActive();
    if (item) openItem(item.id, { forceReader: true });
  };

  const refreshAll = async () => {
    showToast("Refreshing sources…");
    try {
      const payload = await api("GET", "/api/v1/sources");
      const sources = payload?.sources || [];
      await Promise.allSettled(
        sources.map((source) =>
          api("POST", `/api/v1/sources/${encodeURIComponent(source.id)}/refresh`)
        )
      );
      await new Promise((resolve) => window.setTimeout(resolve, 1200));
      await Promise.all([loadSources(), loadChannels(), loadItems({ reset: true }), loadStatus()]);
      showToast("Refresh queued");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const preferredConnectorKinds = new Map([
    ["feed", "rss"],
    ["http", "json"],
  ]);

  const preferredKindForConnector = (kind) =>
    preferredConnectorKinds.get(kind.connector) || kind.kind;

  const renderSourceExamples = () => {
    const container = $("feed-source-examples");
    if (!container) return;
    const examples = state.meta?.source_examples || [];
    container.replaceChildren(
      ...examples.map((example) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "feed-example";
        button.textContent = example.label;
        button.title = example.description || example.label;
        button.setAttribute(
          "aria-label",
          example.description ? `${example.label}: ${example.description}` : example.label
        );
        button.addEventListener("click", () => applySourceExample(example));
        return button;
      })
    );
    const field = $("feed-source-examples-field");
    if (field) field.hidden = examples.length === 0;
  };

  const populateConnectorSelect = (currentKind = "json") => {
    const select = $("feed-source-kind");
    if (!select || !state.meta) return;
    const kinds = (state.meta.pipeline_templates || state.meta.source_kinds || [])
      .filter((kind) => kind.available !== false)
      .map((kind) => ({
        ...kind,
        kind: kind.id || kind.kind,
        connector: kind.connector || "pipeline",
        available: true,
      }));
    const entries = [...kinds];
    const selectedMeta = kindMeta(currentKind);
    if (selectedMeta && !entries.some((kind) => kind.kind === selectedMeta.kind)) {
      entries.unshift(selectedMeta);
    }
    entries.sort((left, right) => left.label.localeCompare(right.label));
    const previous = currentKind || select.value;
    select.replaceChildren(
      ...entries.map((kind) => {
        const option = document.createElement("option");
        option.value = kind.kind;
        option.textContent =
          kind.kind === preferredKindForConnector(kind)
            ? kind.label
            : `${kind.label} · ${kind.connector}`;
        return option;
      })
    );
    if ([...select.options].some((option) => option.value === previous)) {
      select.value = previous;
    } else if (select.options.length) {
      select.value = select.options[0].value;
    }
  };

  const applySourceExample = (example) => {
    if (!example) return;
    state.currentKind = example.kind;
    state.customPipeline = false;
    populateConnectorSelect(example.kind);
    buildSourceFields(example.kind, example.config || {});
    setPipelineEditor(null);
    const name = $("feed-source-name");
    if (name) name.value = example.name || "";
    const labels = $("feed-source-labels");
    if (labels) labels.value = (example.labels || []).join(", ");
    const interval = $("feed-source-interval");
    if (interval) {
      const seconds =
        example.interval_seconds ||
        kindMeta(example.kind)?.default_interval_seconds ||
        900;
      interval.value = String(Math.max(1, Math.round(seconds / 60)));
    }
    const status = $("feed-source-status");
    if (status) {
      status.textContent = `Example selected: ${example.label}`;
      status.dataset.tone = "good";
    }
    $("feed-source-fields")
      ?.querySelector("input:not([type=hidden]), select, textarea")
      ?.focus();
  };

  const kindMeta = (kind) => {
    const templates = (state.meta?.pipeline_templates || []).map((entry) => ({
      ...entry,
      kind: entry.id,
      connector: "pipeline",
      available: true,
    }));
    const entries = templates.length ? templates : state.meta?.source_kinds || [];
    return entries.find((entry) => entry.kind === kind);
  };

  const sourceSupportsOlder = (source) => {
    const template = source.template || source.kind;
    const kind = kindMeta(template);
    if (
      template === "youtube" &&
      !state.credentials.some((credential) => credential.provider === "youtube")
    ) {
      return false;
    }
    if (template === "huggingface" && source.config?.params?.mode !== "daily_papers") {
      return false;
    }
    if (typeof source.supports_backfill === "boolean") {
      return source.supports_backfill;
    }
    return Boolean(
      kind?.supports_backfill &&
        !(template === "huggingface" && source.config?.params?.mode !== "daily_papers")
    );
  };

  const renderSourcePresets = (kind) => {
    const container = $("feed-source-presets");
    if (!container) return;
    const presets = state.presets.get(kind) || [];
    container.replaceChildren(
      ...presets.map((preset) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "feed-preset";
        button.textContent = preset.label;
        button.addEventListener("click", () => applySourcePreset(preset));
        return button;
      })
    );
    container.hidden = presets.length === 0;
  };

  const applySourcePreset = (preset) => {
    if (!state.currentKind) return;
    state.customPipeline = false;
    buildSourceFields(state.currentKind, preset.config || {});
    setPipelineEditor(null);
    const name = $("feed-source-name");
    if (name && preset.name) name.value = preset.name;
    const interval = $("feed-source-interval");
    if (interval) {
      const seconds =
        preset.interval_seconds || kindMeta(state.currentKind)?.default_interval_seconds || 900;
      interval.value = String(Math.max(1, Math.round(seconds / 60)));
    }
    const status = $("feed-source-status");
    if (status) {
      status.textContent = `Preset applied: ${preset.label}`;
      status.dataset.tone = "good";
    }
  };

  const buildSourceFields = (kind, config = {}) => {
    const container = $("feed-source-fields");
    if (!container) return;
    const meta = kindMeta(kind);
    renderSourcePresets(kind);
    container.replaceChildren();
    if (!meta) return;
    for (const field of meta.fields || []) {
      const label = document.createElement(field.type === "checks" ? "div" : "label");
      label.className = "field";
      const title = document.createElement("span");
      title.textContent = field.label;
      if (field.required) {
        const required = document.createElement("span");
        required.className = "muted";
        required.textContent = " *";
        title.append(required);
      }
      label.append(title);

      let input;
      const value = Object.prototype.hasOwnProperty.call(config, field.key) ? config[field.key] : field.default;
      if (field.type === "credential") {
        input = document.createElement("select");
        const credentials =
          kind === "twitch"
            ? state.credentials.filter(
                (credential) => credential.provider === "twitch"
              )
            : state.credentials;
        const empty = document.createElement("option");
        empty.value = "";
        empty.textContent = credentials.length
          ? "Choose a connection…"
          : "No connections yet — add one in Sources → Connections";
        input.append(empty);
        for (const credential of credentials) {
          const option = document.createElement("option");
          option.value = credential.id;
          option.textContent = `${credential.name} (${credential.provider})`;
          input.append(option);
        }
        input.value = value === undefined || value === null ? "" : String(value);
      } else if (field.type === "select") {
        input = document.createElement("select");
        for (const option of field.options || []) {
          const node = document.createElement("option");
          node.value = option.value;
          node.textContent = option.label || option.value;
          input.append(node);
        }
        input.value = String(value ?? field.default ?? field.options?.[0]?.value ?? "");
      } else if (field.type === "checks") {
        input = document.createElement("div");
        input.className = "feed-check-list";
        const selected = new Set(
          Array.isArray(value)
            ? value.map(String)
            : String(value ?? "")
                .split(",")
                .map((entry) => entry.trim())
                .filter(Boolean)
        );
        if (!value && Array.isArray(field.default)) {
          field.default.forEach((entry) => selected.add(String(entry)));
        }
        for (const option of field.options || []) {
          const item = document.createElement("label");
          const box = document.createElement("input");
          box.type = "checkbox";
          box.value = option.value;
          box.checked = selected.has(option.value);
          box.dataset.feedCheckValue = "true";
          const text = document.createElement("span");
          text.textContent = option.label || option.value;
          item.append(box, text);
          input.append(item);
        }
      } else if (field.type === "boolean") {
        input = document.createElement("input");
        input.type = "checkbox";
        input.checked = Boolean(value ?? field.default);
      } else if (field.type === "json") {
        input = document.createElement("textarea");
        input.rows = 7;
        input.className = "mono";
        input.value =
          value === undefined || value === null
            ? ""
            : typeof value === "string"
              ? value
              : JSON.stringify(value, null, 2);
      } else {
        input = document.createElement("input");
        input.type = field.type === "number" ? "number" : "text";
        if (field.type === "number") {
          input.step = "1";
          input.min = "0";
        }
        input.value = value === undefined || value === null ? "" : String(value);
      }
      input.dataset.feedField = field.key;
      input.dataset.feedType = field.type;
      input.dataset.feedLabel = field.label;
      if (field.required && field.type !== "checks") input.required = true;
      if (field.placeholder && field.type !== "checks") input.placeholder = field.placeholder;
      label.append(input);
      if (field.help) {
        const help = document.createElement("small");
        help.className = "muted";
        help.textContent = field.help;
        label.append(help);
      }
      container.append(label);
    }
    const help = $("feed-source-help");
    if (help) {
      help.textContent = meta.docs ? `Source docs: ${meta.docs}` : "";
    }
  };

  const collectSourceConfig = () => {
    const config = {};
    document.querySelectorAll("[data-feed-field]").forEach((input) => {
      const key = input.dataset.feedField;
      const type = input.dataset.feedType;
      if (type === "checks") {
        config[key] = [
          ...input.querySelectorAll("[data-feed-check-value]:checked"),
        ].map((box) => box.value);
      } else if (type === "boolean") {
        config[key] = Boolean(input.checked);
      } else if (type === "number") {
        if (input.value !== "") config[key] = Number(input.value);
      } else if (type === "json") {
        const raw = String(input.value || "").trim();
        if (raw) {
          try {
            config[key] = JSON.parse(raw);
          } catch {
            throw new Error(`${input.dataset.feedLabel || key} is not valid JSON`);
          }
        }
      } else if (String(input.value).trim() !== "") {
        config[key] = String(input.value).trim();
      }
    });
    return config;
  };

  const pipelineTextarea = () => $("feed-source-pipeline");
  const pipelineOutput = () => $("feed-source-pipeline-output");
  const showPipelineOutput = (value) => {
    const output = pipelineOutput();
    if (!output) return;
    output.hidden = false;
    output.textContent =
      typeof value === "string" ? value : JSON.stringify(value, null, 2);
  };
  const setPipelineEditor = (pipeline, { dirty = false, open = false } = {}) => {
    const textarea = pipelineTextarea();
    if (!textarea) return;
    textarea.value = pipeline ? JSON.stringify(pipeline, null, 2) : "";
    textarea.dataset.dirty = dirty ? "1" : "0";
    state.pipelineDirty = dirty;
    if (open) $("feed-source-pipeline-editor")?.setAttribute("open", "");
    const output = pipelineOutput();
    if (output) {
      output.hidden = true;
      output.textContent = "";
    }
  };
  const templatePipeline = async () => {
    const template = $("feed-source-kind")?.value;
    if (!template) throw new Error("Choose a pipeline template first.");
    const built = await api("POST", "/api/v1/sources/pipeline/build", {
      template,
      params: collectSourceConfig(),
    });
    setPipelineEditor(built.pipeline, { dirty: false });
    return built.pipeline;
  };
  const editorPipeline = async ({ reload = false } = {}) => {
    const textarea = pipelineTextarea();
    const raw = String(textarea?.value || "").trim();
    const dirty = textarea?.dataset.dirty === "1" || state.pipelineDirty;
    if (!reload && raw && dirty) {
      try {
        return JSON.parse(raw);
      } catch {
        throw new Error("Pipeline JSON is not valid JSON.");
      }
    }
    return templatePipeline();
  };
  const validatePipelineEditor = async () => {
    const status = $("feed-source-status");
    try {
      if (status) {
        status.textContent = "Validating…";
        status.dataset.tone = "";
      }
      const pipeline = await editorPipeline();
      const result = await api("POST", "/api/v1/sources/pipeline/validate", {
        pipeline,
        template: state.pipelineDirty ? null : $("feed-source-kind")?.value || null,
      });
      showPipelineOutput(result);
      if (status) {
        status.textContent = "Pipeline is valid.";
        status.dataset.tone = "good";
      }
    } catch (error) {
      showPipelineOutput(errorMessage(error));
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };
  const tracePipelineEditor = async () => {
    const status = $("feed-source-status");
    try {
      if (status) {
        status.textContent = "Tracing…";
        status.dataset.tone = "";
      }
      const pipeline = await editorPipeline();
      const trace = await api("POST", "/api/v1/sources/pipeline/trace", {
        pipeline,
        template: state.pipelineDirty ? null : $("feed-source-kind")?.value || null,
        max_items: 3,
      });
      showPipelineOutput(trace);
      if (status) {
        status.textContent = trace.items?.length
          ? `Trace returned ${trace.items.length} item(s).`
          : "Trace completed with no items.";
        status.dataset.tone = trace.items?.length ? "good" : "";
      }
    } catch (error) {
      showPipelineOutput(errorMessage(error));
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const rememberModalFocus = () => {
    const open = [...document.querySelectorAll(".feed-modal-backdrop")].some(
      (modal) => !modal.hidden
    );
    if (!open) state.modalReturnFocus = document.activeElement;
  };

  const showConfirmChoice = ({
    title = "Confirm action",
    message = "",
    confirmLabel = "Confirm",
    danger = false,
    optionLabel = null,
    optionChecked = false,
  } = {}) => {
    const modal = $("feed-confirm-modal");
    const accept = $("feed-confirm-accept");
    const cancel = $("feed-confirm-cancel");
    if (!modal || !accept || !cancel) {
      return Promise.resolve({ confirmed: false, checked: false });
    }
    rememberModalFocus();
    setText("feed-confirm-title", title);
    setText("feed-confirm-message", message);
    accept.textContent = confirmLabel;
    accept.classList.toggle("is-danger", danger);
    const optionWrap = $("feed-confirm-option-wrap");
    const option = $("feed-confirm-option");
    setText("feed-confirm-option-label", optionLabel || "");
    if (optionWrap && option) {
      optionWrap.hidden = !optionLabel;
      option.checked = Boolean(optionChecked);
    }
    modal.hidden = false;
    cancel.focus();
    return new Promise((resolve) => {
      const controller = new AbortController();
      state.confirmResolver = (value) => {
        controller.abort();
        state.confirmResolver = null;
        if (value && typeof value === "object") resolve(value);
        else {
          resolve({
            confirmed: Boolean(value),
            checked: Boolean(option?.checked),
          });
        }
      };
      const choose = (value) => {
        const finish = state.confirmResolver;
        if (finish) finish(value);
        closeModal("feed-confirm-modal");
      };
      accept.addEventListener("click", () => choose(true), {
        signal: controller.signal,
      });
      cancel.addEventListener("click", () => choose(false), {
        signal: controller.signal,
      });
    });
  };

  const showConfirm = async (options = {}) =>
    (await showConfirmChoice(options)).confirmed;

  const folderOptionRows = (excludeId = null) => {
    const excluded = new Set();
    if (excludeId) {
      const mark = (id) => {
        excluded.add(id);
        state.folders
          .filter((folder) => folder.parent_id === id)
          .forEach((folder) => mark(folder.id));
      };
      mark(excludeId);
    }
    const rows = [];
    const walk = (parentId, depth) => {
      state.folders
        .filter((folder) => (folder.parent_id || null) === parentId)
        .sort((left, right) => left.name.localeCompare(right.name))
        .forEach((folder) => {
          if (!excluded.has(folder.id)) {
            rows.push({
              id: folder.id,
              name: folder.name,
              hidden: Boolean(folder.hidden),
              label: `${"\u00a0".repeat(depth * 2)}${folder.name}${
                folder.hidden ? " (hidden)" : ""
              }`,
            });
          }
          walk(folder.id, depth + 1);
        });
    };
    walk(null, 0);
    return rows;
  };

  const fillFolderSelect = (
    select,
    selected,
    excludeId = null,
    rootLabel = "Top level"
  ) => {
    if (!select) return;
    const root = document.createElement("option");
    root.value = "";
    root.textContent = rootLabel;
    select.replaceChildren(
      root,
      ...folderOptionRows(excludeId).map((folder) => {
        const option = document.createElement("option");
        option.value = folder.id;
        option.textContent = folder.label;
        return option;
      })
    );
    select.value = selected || "";
  };

  const openFolderModal = (folder = null) => {
    rememberModalFocus();
    state.editFolderId = folder?.id || null;
    setText("feed-folder-modal-eyebrow", folder ? "Edit folder" : "New folder");
    setText("feed-folder-modal-title", folder ? folder.name : "Add folder");
    const name = $("feed-folder-name");
    if (name) name.value = folder?.name || "";
    const hidden = $("feed-folder-hidden");
    if (hidden) hidden.checked = Boolean(folder?.hidden);
    fillFolderSelect(
      $("feed-folder-parent"),
      folder?.parent_id || "",
      folder?.id || null
    );
    const remove = $("feed-folder-delete");
    if (remove) remove.hidden = !folder;
    const status = $("feed-folder-status");
    if (status) {
      status.textContent = "";
      status.dataset.tone = "";
    }
    const modal = $("feed-folder-modal");
    if (modal) modal.hidden = false;
    name?.focus();
  };

  const saveFolder = async (event) => {
    event.preventDefault();
    const name = String($("feed-folder-name")?.value || "").trim();
    const status = $("feed-folder-status");
    if (!name) {
      if (status) {
        status.textContent = "A folder name is required.";
        status.dataset.tone = "bad";
      }
      return;
    }
    const parent = $("feed-folder-parent")?.value || "";
    const body = {
      name,
      parent_id: parent,
      hidden: Boolean($("feed-folder-hidden")?.checked),
    };
    try {
      if (status) {
        status.textContent = "Saving…";
        status.dataset.tone = "";
      }
      if (state.editFolderId) {
        await api(
          "PATCH",
          `/api/v1/folders/${encodeURIComponent(state.editFolderId)}`,
          body
        );
      } else {
        await api("POST", "/api/v1/folders", body);
      }
      closeModal("feed-folder-modal");
      if (!state.sourcesExpanded) {
        state.sourcesExpanded = true;
        saveSourcesExpanded();
        applySourcesExpanded();
      }
      await loadSources();
      showToast(state.editFolderId ? "Folder updated" : "Folder added");
      state.editFolderId = null;
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const setFolderHidden = async (id, hidden) => {
    try {
      await api("PATCH", `/api/v1/folders/${encodeURIComponent(id)}`, { hidden });
      await loadSources();
      showToast(hidden ? "Folder hidden" : "Folder shown");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const deleteFolder = async (id) => {
    const folder = state.folders.find((entry) => entry.id === id);
    if (!folder) return;
    const count = folderSourceCount(folder.id, state.sources);
    const choice = await showConfirmChoice({
      title: "Delete folder?",
      message:
        count > 0
          ? `Delete the “${folder.name}” folder? Sources and subfolders move up one level by default.`
          : `Delete the “${folder.name}” folder? Its subfolders move up one level.`,
      confirmLabel: "Delete folder",
      danger: true,
      optionLabel:
        count > 0
          ? `Also delete all ${fmtNumber(count)} configured source${
              count === 1 ? "" : "s"
            } in this folder and its subfolders (items and saved state are removed)`
          : null,
      optionChecked: false,
    });
    if (!choice.confirmed) return;
    try {
      const query = choice.checked ? "?delete_sources=true" : "";
      await api(
        "DELETE",
        `/api/v1/folders/${encodeURIComponent(id)}${query}`
      );
      if (state.editFolderId === id) closeModal("feed-folder-modal");
      if (choice.checked && state.selected) closeReader();
      await Promise.all([
        loadSources(),
        loadChannels(),
        choice.checked ? loadItems({ reset: true }) : Promise.resolve(),
        loadStatus(),
      ]);
      showToast(
        choice.checked ? "Folder and its sources deleted" : "Folder deleted"
      );
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const openSourceModal = (source = null, { duplicate = false } = {}) => {
    rememberModalFocus();
    state.editSourceId = duplicate ? null : source?.id || null;
    state.currentKind = source?.template || source?.kind || null;
    state.customPipeline = Boolean(source && !source.template);
    const sourcePipeline = duplicate ? null : source?.config?.pipeline || null;
    setPipelineEditor(sourcePipeline, {
      dirty: state.customPipeline,
      open: state.customPipeline,
    });
    const modal = $("feed-source-modal");
    if (!modal) return;
    setText(
      "feed-source-modal-eyebrow",
      duplicate ? "Duplicate source" : source ? "Edit source" : "New source"
    );
    setText(
      "feed-source-modal-title",
      duplicate ? `Copy of ${source.name}` : source ? source.name : "Add source"
    );
    const examplesField = $("feed-source-examples-field");
    if (examplesField) examplesField.hidden = Boolean(source);
    const select = $("feed-source-kind");
    if (select) {
      populateConnectorSelect(source?.template || source?.kind || "json");
      select.disabled = Boolean(source);
      if (source) {
        const sourceKind = source.template || source.kind;
        if (![...select.options].some((option) => option.value === sourceKind)) {
          const option = document.createElement("option");
          option.value = sourceKind;
          option.textContent = sourceKind;
          select.append(option);
        }
        select.value = sourceKind;
      }
      state.currentKind = select.value;
      buildSourceFields(state.currentKind, source?.config?.params || source?.config || {});
      const name = $("feed-source-name");
      if (name) {
        name.value = source
          ? duplicate
            ? `${source.name} copy`
            : source.name
          : "";
      }
      const interval = $("feed-source-interval");
      if (interval) {
        const kind = kindMeta(state.currentKind);
        const seconds = source?.interval_seconds || kind?.default_interval_seconds || 900;
        interval.value = String(Math.max(1, Math.round(seconds / 60)));
      }
      const labels = $("feed-source-labels");
      if (labels) labels.value = (source?.labels || []).join(", ");
      const retention = $("feed-source-retention-days");
      if (retention) {
        retention.value = source?.retention_days ? String(source.retention_days) : "";
        const defaultDays = Number(state.status?.config?.retention_days || 0);
        retention.placeholder = defaultDays
          ? `Use default (${defaultDays} days)`
          : "Use module default";
      }
      fillFolderSelect(
        $("feed-source-folder"),
        source?.folder_id || "",
        null,
        "Top level"
      );
      const enabled = $("feed-source-enabled");
      if (enabled) enabled.checked = source ? Boolean(source.enabled) : true;
      const hidden = $("feed-source-hidden");
      if (hidden) hidden.checked = duplicate ? false : Boolean(source?.hidden);
    }
    const status = $("feed-source-status");
    if (status) {
      status.textContent = "";
      status.dataset.tone = "";
    }
    modal.hidden = false;
    const first = modal.querySelector(
      "input:not([type=hidden]), select:not([disabled]), textarea:not([disabled])"
    );
    first?.focus();
  };

  const closeModal = (id) => {
    const modal = $(id);
    if (!modal) return;
    const wasOpen = !modal.hidden;
    modal.hidden = true;
    if (wasOpen && id === "feed-confirm-modal" && state.confirmResolver) {
      const resolve = state.confirmResolver;
      state.confirmResolver = null;
      resolve({ confirmed: false, checked: false });
    }
    if (wasOpen && state.modalReturnFocus) {
      const target = state.modalReturnFocus;
      state.modalReturnFocus = null;
      if (target?.isConnected) target.focus();
    }
  };

  const saveSource = async (event) => {
    event.preventDefault();
    const kind = state.editSourceId
      ? (state.sources.find((source) => source.id === state.editSourceId)?.template ||
        state.sources.find((source) => source.id === state.editSourceId)?.kind)
      : $("feed-source-kind")?.value;
    if (!kind) return;
    const status = $("feed-source-status");
    const custom = state.pipelineDirty || state.customPipeline;
    let config;
    let saveKind = kind;
    try {
      config = custom ? { pipeline: await editorPipeline() } : collectSourceConfig();
      if (custom) saveKind = "pipeline";
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
      return;
    }
    const name = $("feed-source-name")?.value.trim();
    const intervalMinutes = Number($("feed-source-interval")?.value || 0);
    const labels = String($("feed-source-labels")?.value || "")
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean);
    const enabled = Boolean($("feed-source-enabled")?.checked);
    const hidden = Boolean($("feed-source-hidden")?.checked);
    const retentionRaw = String($("feed-source-retention-days")?.value || "").trim();
    const retentionDays = retentionRaw ? Number(retentionRaw) : null;
    if (
      retentionDays !== null &&
      (!Number.isInteger(retentionDays) || retentionDays < 1 || retentionDays > 3650)
    ) {
      if (status) {
        status.textContent = "Retention must be between 1 and 3650 days, or blank for the default.";
        status.dataset.tone = "bad";
      }
      return;
    }
    const body = {
      kind: saveKind,
      config,
      labels,
      enabled,
      hidden,
      folder_id: $("feed-source-folder")?.value || "",
      interval_seconds: Math.max(60, Math.round((intervalMinutes || 15) * 60)),
      retention_days: retentionDays,
    };
    if (name) body.name = name;
    try {
      if (status) {
        status.textContent = "Saving…";
        status.dataset.tone = "";
      }
      if (state.editSourceId) {
        await api("PATCH", `/api/v1/sources/${encodeURIComponent(state.editSourceId)}`, body);
      } else {
        await api("POST", "/api/v1/sources", body);
      }
      closeModal("feed-source-modal");
      if (!state.sourcesExpanded) {
        state.sourcesExpanded = true;
        saveSourcesExpanded();
        applySourcesExpanded();
      }
      await Promise.all([loadSources(), loadChannels(), loadItems({ reset: true }), loadStatus()]);
      showToast(state.editSourceId ? "Source updated" : "Source added");
      state.editSourceId = null;
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const testSource = async () => {
    const kind = state.editSourceId
      ? (state.sources.find((source) => source.id === state.editSourceId)?.template ||
        state.sources.find((source) => source.id === state.editSourceId)?.kind)
      : $("feed-source-kind")?.value;
    if (!kind) return;
    const status = $("feed-source-status");
    try {
      if (status) {
        status.textContent = "Testing…";
        status.dataset.tone = "";
      }
      const custom = state.pipelineDirty || state.customPipeline;
      const config = custom ? { pipeline: await editorPipeline() } : collectSourceConfig();
      const result = await api("POST", "/api/v1/sources/test", {
        kind: custom ? "pipeline" : kind,
        config,
      });
      const sample = result?.items?.[0];
      if (status) {
        status.textContent = sample
          ? `OK · ${sample.title}`
          : "The source responded but returned no items.";
        status.dataset.tone = sample ? "good" : "";
      }
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const renderManageSources = () => {
    const list = $("feed-manage-sources");
    if (!list) return;
    const expandButton = $("feed-manage-expand");
    const allExpanded =
      state.folders.length > 0 &&
      state.folders.every((folder) => state.manageExpandedFolders.has(folder.id));
    if (expandButton) {
      expandButton.hidden = !state.folders.length;
      expandButton.textContent = allExpanded ? "Collapse all" : "Expand all";
    }

    if (!state.sources.length && !state.folders.length) {
      const empty = document.createElement("p");
      empty.className = "small muted feed-manage-empty";
      empty.textContent = "No sources yet. Use Add source to create one.";
      list.replaceChildren(empty);
      return;
    }

    const knownFolders = new Set(state.folders.map((folder) => folder.id));
    const rootSources = state.sources.filter(
      (source) => !source.folder_id || !knownFolders.has(source.folder_id)
    );

    const badge = (text) => {
      const element = document.createElement("span");
      element.className = "feed-source-hidden";
      element.textContent = text;
      return element;
    };

    const renderSourceRow = (source, depth) => {
      const row = document.createElement("div");
      row.className = "feed-manage-source";
      row.style.paddingLeft = `${10 + depth * 16}px`;
      row.dataset.error = String(Boolean(source.last_error));
      row.dataset.attention = String(Boolean(source.needs_attention));
      row.dataset.hidden = String(Boolean(source.hidden));

      const info = document.createElement("div");
      info.className = "feed-manage-source-info";
      const name = document.createElement("div");
      name.className = "feed-manage-source-name";
      const dot = document.createElement("span");
      dot.className = "feed-source-dot";
      dot.dataset.kind = (source.template || source.kind);
      const label = document.createElement("span");
      label.textContent = source.name;
      name.append(dot, label);
      if (!source.enabled) name.append(badge("paused"));
      if (source.hidden) name.append(badge("hidden"));

      const meta = document.createElement("p");
      meta.className = "feed-manage-source-meta";
      const intervalMinutes = Math.max(1, Math.round(source.interval_seconds / 60));
      const pieces = [
        (source.template || source.kind),
        `${intervalMinutes}m`,
        `${fmtNumber(source.item_count)} items`,
      ];
      if (source.needs_attention) pieces.push("needs attention");
      if (source.last_success_at) pieces.push(`ok ${fmtAgo(source.last_success_at)}`);
      if (source.next_fetch_at) pieces.push(`next ${fmtNext(source.next_fetch_at)}`);
      if (source.last_error) pieces.push(source.last_error);
      meta.textContent = pieces.join(" · ");
      info.append(name, meta);

      const actions = document.createElement("div");
      actions.className = "feed-manage-source-actions";
      const edit = document.createElement("button");
      edit.type = "button";
      edit.className = "button ghost";
      edit.textContent = "Edit";
      edit.addEventListener("click", () => openSourceModal(source));

      const more = document.createElement("button");
      more.type = "button";
      more.className = "icon-button feed-manage-more";
      more.textContent = "⋯";
      more.title = "Source actions";
      more.setAttribute("aria-label", `Actions for ${source.name}`);
      more.setAttribute("aria-haspopup", "menu");
      more.addEventListener("click", (event) => {
        event.stopPropagation();
        const rect = more.getBoundingClientRect();
        openSourceMenu(source, rect.left, rect.bottom + 4, more);
      });

      actions.append(edit, more);
      row.append(info, actions);
      return row;
    };

    const renderFolder = (folder, depth) => {
      const branch = document.createElement("div");
      branch.className = "feed-manage-branch";
      const expanded = state.manageExpandedFolders.has(folder.id);
      const count = folderSourceCount(folder.id, state.sources);
      const subfolders = state.folders.filter(
        (child) => child.parent_id === folder.id
      ).length;

      const row = document.createElement("div");
      row.className = "feed-manage-folder-row";
      row.dataset.hidden = String(Boolean(folder.hidden));
      row.style.paddingLeft = `${8 + depth * 16}px`;

      const toggle = document.createElement("button");
      toggle.type = "button";
      toggle.className = "feed-manage-folder-toggle";
      toggle.setAttribute("aria-expanded", String(expanded));
      const chevron = document.createElement("span");
      chevron.className = "feed-manage-folder-chevron";
      chevron.textContent = "›";
      chevron.setAttribute("aria-hidden", "true");
      const label = document.createElement("span");
      label.className = "feed-manage-folder-label";
      const name = document.createElement("span");
      name.className = "feed-manage-folder-name";
      name.textContent = folder.name;
      const meta = document.createElement("span");
      meta.className = "feed-manage-folder-meta";
      const pieces = [
        `${fmtNumber(count)} source${count === 1 ? "" : "s"}`,
      ];
      if (subfolders) {
        pieces.push(`${fmtNumber(subfolders)} subfolder${subfolders === 1 ? "" : "s"}`);
      }
      if (folder.hidden) pieces.push("hidden");
      meta.textContent = pieces.join(" · ");
      label.append(name, meta);
      toggle.append(chevron, label);
      toggle.addEventListener("click", () => {
        if (state.manageExpandedFolders.has(folder.id)) {
          state.manageExpandedFolders.delete(folder.id);
        } else {
          state.manageExpandedFolders.add(folder.id);
        }
        renderManageSources();
      });

      const actions = document.createElement("div");
      actions.className = "feed-manage-folder-actions";
      const more = document.createElement("button");
      more.type = "button";
      more.className = "icon-button feed-manage-more";
      more.textContent = "⋯";
      more.title = "Folder actions";
      more.setAttribute("aria-label", `Actions for ${folder.name}`);
      more.setAttribute("aria-haspopup", "menu");
      more.addEventListener("click", (event) => {
        event.stopPropagation();
        const rect = more.getBoundingClientRect();
        openFolderMenu(folder, rect.left, rect.bottom + 4, more);
      });
      actions.append(more);
      row.append(toggle, actions);

      const children = document.createElement("div");
      children.className = "feed-manage-folder-children";
      children.hidden = !expanded;
      children.append(
        ...state.sources
          .filter((source) => source.folder_id === folder.id)
          .map((source) => renderSourceRow(source, depth + 1)),
        ...state.folders
          .filter((child) => (child.parent_id || null) === folder.id)
          .sort((left, right) => left.name.localeCompare(right.name))
          .map((child) => renderFolder(child, depth + 1))
      );
      branch.append(row, children);
      return branch;
    };

    const folders = state.folders
      .filter((folder) => !folder.parent_id)
      .sort((left, right) => left.name.localeCompare(right.name))
      .map((folder) => renderFolder(folder, 0));

    const nodes = [...folders];
    if (rootSources.length && folders.length) {
      const heading = document.createElement("div");
      heading.className = "feed-manage-group-label";
      heading.textContent = "Unfiled sources";
      nodes.push(heading);
    }
    nodes.push(...rootSources.map((source) => renderSourceRow(source, 0)));
    list.replaceChildren(...nodes);
  };

  const renderHiddenItems = (items) => {
    const list = $("feed-hidden-list");
    if (!list) return;
    setText(
      "feed-hidden-heading",
      items.length ? `Hidden items (${items.length}${items.length === 100 ? "+" : ""})` : "Hidden items"
    );
    if (!items.length) {
      const empty = document.createElement("p");
      empty.className = "small muted";
      empty.textContent = "No hidden items.";
      list.replaceChildren(empty);
      return;
    }
    list.replaceChildren(
      ...items.map((item) => {
        const row = document.createElement("div");
        row.className = "feed-hidden-row";
        const info = document.createElement("div");
        info.className = "feed-hidden-info";
        const title = document.createElement("div");
        title.className = "feed-hidden-title";
        title.textContent = item.title;
        const meta = document.createElement("small");
        meta.className = "muted";
        meta.textContent = `${item.source_name}${
          item.published_at ? ` · ${fmtRelative(item.published_at)}` : ""
        }`;
        info.append(title, meta);
        const restore = document.createElement("button");
        restore.type = "button";
        restore.className = "button ghost";
        restore.textContent = "Restore";
        restore.addEventListener("click", async () => {
          restore.disabled = true;
          try {
            await api("POST", `/api/v1/items/${encodeURIComponent(item.id)}/state`, {
              hidden: false,
            });
            recordInteraction(item.id, "unhide");
            await Promise.all([
              loadHiddenItems(),
              loadSources(),
              loadChannels(),
              loadItems({ reset: true }),
              loadStatus(),
            ]);
            showToast("Item restored");
          } catch (error) {
            restore.disabled = false;
            showToast(errorMessage(error), "bad");
          }
        });
        row.append(info, restore);
        return row;
      })
    );
  };

  const loadHiddenItems = async () => {
    const list = $("feed-hidden-list");
    if (list) {
      list.replaceChildren();
      const loading = document.createElement("p");
      loading.className = "small muted";
      loading.textContent = "Loading hidden items…";
      list.append(loading);
    }
    try {
      const payload = await api("GET", "/api/v1/items/hidden?limit=100");
      renderHiddenItems(Array.isArray(payload?.items) ? payload.items : []);
    } catch (error) {
      renderHiddenItems([]);
      showToast(errorMessage(error), "bad");
    }
  };

  const openManage = () => {
    state.manageReturnFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    state.openToken += 1;
    flushDwell();
    window.clearTimeout(state.readTimer);
    state.selected = null;
    state.activeIndex = -1;
    state.manageOpen = true;
    clearRelated();
    renderList();
    const hiddenToggle = $("feed-show-hidden-sources");
    if (hiddenToggle) hiddenToggle.checked = state.showHiddenSources;
    const blurToggle = $("feed-blur-sensitive");
    if (blurToggle) blurToggle.checked = state.blurSensitiveThumbnails;
    renderManageSources();
    renderManageCredentials();
    renderManageChannels();
    renderRankStatus();
    updateMaintenanceDescription();
    loadRankStatus();
    loadHiddenItems();
    openReaderPane("manage");
    closeRail();
    $("feed-manage-title")?.focus();
  };


  const splitList = (id) =>
    String($(id)?.value || "")
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean);

  const fillList = (id, values = []) => {
    const input = $(id);
    if (input) input.value = (values || []).join(", ");
  };

  const collectChannelFilter = () => ({
    labels: splitList("feed-channel-labels"),
    folder_ids: [
      ...document.querySelectorAll("[data-channel-folder]:checked"),
    ].map((input) => input.value),
    include_tags: splitList("feed-channel-include-tags"),
    exclude_tags: splitList("feed-channel-exclude-tags"),
    include_keywords: splitList("feed-channel-include-keywords"),
    exclude_keywords: splitList("feed-channel-exclude-keywords"),
    include_authors: splitList("feed-channel-include-authors"),
    exclude_authors: splitList("feed-channel-exclude-authors"),
    include_domains: splitList("feed-channel-include-domains"),
    exclude_domains: splitList("feed-channel-exclude-domains"),
    languages: splitList("feed-channel-languages"),
    media_only: Boolean($("feed-channel-media")?.checked),
    max_age_hours: Number($("feed-channel-max-age")?.value) || null,
    explicit_sources: !Boolean($("feed-channel-all-sources")?.checked),
  });

  const channelSourceIds = () =>
    $("feed-channel-all-sources")?.checked
      ? []
      : [...document.querySelectorAll("[data-channel-source]:checked")].map(
          (input) => input.value
        );

  const applyChannelSourceScope = () => {
    const all = Boolean($("feed-channel-all-sources")?.checked);
    const container = $("feed-channel-sources");
    if (!container) return;
    container.dataset.disabled = String(all);
    container.querySelectorAll("[data-channel-source]").forEach((input) => {
      input.disabled = all;
    });
  };

  const renderChannelSourcePicker = (selected = []) => {
    const container = $("feed-channel-sources");
    if (!container) return;
    const chosen = new Set(selected);
    if (!state.sources.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No sources yet. Add a source first.";
      container.replaceChildren(empty);
      return;
    }
    container.replaceChildren(
      ...state.sources.map((source) => {
        const label = document.createElement("label");
        const input = document.createElement("input");
        input.type = "checkbox";
        input.dataset.channelSource = "true";
        input.value = source.id;
        input.checked = chosen.has(source.id);
        const name = document.createElement("span");
        name.textContent = source.name;
        name.title = source.name;
        label.append(input, name);
        return label;
      })
    );
  };

  const renderChannelFolderPicker = (selected = []) => {
    const container = $("feed-channel-folders");
    if (!container) return;
    const rows = folderOptionRows();
    if (!rows.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No folders yet. Create one with Sources +.";
      container.replaceChildren(empty);
      return;
    }
    const chosen = new Set(selected);
    container.replaceChildren(
      ...rows.map((folder) => {
        const label = document.createElement("label");
        const input = document.createElement("input");
        input.type = "checkbox";
        input.dataset.channelFolder = "true";
        input.value = folder.id;
        input.checked = chosen.has(folder.id);
        const name = document.createElement("span");
        name.textContent = folder.label;
        name.title = folderPath(folder.id) || folder.name;
        label.append(input, name);
        return label;
      })
    );
  };

  const updateChannelPreview = () => {
    const preview = $("feed-channel-preview");
    if (!preview) return;
    preview.textContent = "Preview: checking…";
    window.clearTimeout(state.channelPreviewTimer);
    state.channelPreviewTimer = window.setTimeout(async () => {
      try {
        const counts = await api("POST", "/api/v1/channels/preview", {
          filter: collectChannelFilter(),
          source_ids: channelSourceIds(),
        });
        preview.textContent = `Preview: ${fmtNumber(counts.total)} items`;
      } catch (error) {
        preview.textContent = `Preview: ${errorMessage(error)}`;
      }
    }, 260);
  };

  const splitViewValues = (value) =>
    String(value || "")
      .split(",")
      .map((entry) => entry.trim())
      .filter(Boolean);

  const viewTextField = (label, field, values, placeholder = "") => {
    const wrapper = document.createElement("label");
    wrapper.className = "field";
    const name = document.createElement("span");
    name.textContent = label;
    const input = document.createElement("input");
    input.type = "text";
    input.dataset.viewField = field;
    input.value = Array.isArray(values) ? values.join(", ") : values || "";
    input.placeholder = placeholder;
    wrapper.append(name, input);
    return wrapper;
  };

  const viewFolderPicker = (selected = []) => {
    const wrapper = document.createElement("div");
    wrapper.className = "field";
    const title = document.createElement("span");
    title.textContent = "Require source folders (includes subfolders)";
    const list = document.createElement("div");
    list.className = "feed-check-list";
    const rows = folderOptionRows();
    if (!rows.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No folders yet.";
      list.replaceChildren(empty);
    } else {
      const chosen = new Set(selected || []);
      list.replaceChildren(
        ...rows.map((folder) => {
          const label = document.createElement("label");
          const input = document.createElement("input");
          input.type = "checkbox";
          input.dataset.viewFolder = "true";
          input.value = folder.id;
          input.checked = chosen.has(folder.id);
          const name = document.createElement("span");
          name.textContent = folder.label;
          name.title = folderPath(folder.id) || folder.name;
          label.append(input, name);
          return label;
        })
      );
    }
    wrapper.append(title, list);
    return wrapper;
  };

  const addChannelViewRow = (view = {}) => {
    const container = $("feed-channel-views-editor");
    if (!container) return null;
    $("feed-channel-views-empty")?.remove();
    const row = document.createElement("div");
    row.className = "feed-channel-view";
    row.dataset.channelView = "true";
    row.dataset.viewId = view.id || "";

    const head = document.createElement("div");
    head.className = "row spread feed-channel-view-head";
    const name = document.createElement("input");
    name.type = "text";
    name.maxLength = 40;
    name.placeholder = "View name, e.g. Music";
    name.dataset.viewField = "name";
    name.value = view.name || "";
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "button ghost";
    remove.textContent = "Remove";
    remove.addEventListener("click", () => {
      row.remove();
      const host = $("feed-channel-views-editor");
      if (host && !host.querySelector("[data-channel-view]")) {
        const empty = document.createElement("p");
        empty.className = "small muted";
        empty.id = "feed-channel-views-empty";
        empty.textContent = "No view filters yet.";
        host.append(empty);
      }
    });
    head.append(name, remove);

    const details = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "Filter rules";
    const grid = document.createElement("div");
    grid.className = "feed-form-grid";
    grid.append(
      viewTextField(
        "Require source labels",
        "source_labels",
        view.source_labels,
        "vtuber-clips"
      ),
      viewTextField(
        "Exclude source labels",
        "exclude_source_labels",
        view.exclude_source_labels,
        "vtuber-news"
      ),
      viewTextField("Include tags", "include_tags", view.include_tags),
      viewTextField("Exclude tags", "exclude_tags", view.exclude_tags),
      viewTextField(
        "Include keywords",
        "include_keywords",
        view.include_keywords,
        "clip, highlights"
      ),
      viewTextField(
        "Exclude keywords",
        "exclude_keywords",
        view.exclude_keywords,
        "news"
      ),
      viewTextField("Include authors", "include_authors", view.include_authors),
      viewTextField("Exclude authors", "exclude_authors", view.exclude_authors),
      viewTextField("Include domains", "include_domains", view.include_domains),
      viewTextField("Exclude domains", "exclude_domains", view.exclude_domains),
      viewTextField("Languages", "languages", view.languages, "en, ja"),
      (() => {
        const wrapper = document.createElement("label");
        wrapper.className = "field";
        const label = document.createElement("span");
        label.textContent = "Max age (hours)";
        const input = document.createElement("input");
        input.type = "number";
        input.min = "1";
        input.max = "8760";
        input.step = "1";
        input.dataset.viewField = "max_age_hours";
        input.value = view.max_age_hours || "";
        wrapper.append(label, input);
        return wrapper;
      })()
    );
    const media = document.createElement("label");
    media.className = "feed-check";
    const mediaInput = document.createElement("input");
    mediaInput.type = "checkbox";
    mediaInput.dataset.viewField = "media_only";
    mediaInput.checked = Boolean(view.media_only);
    const mediaLabel = document.createElement("span");
    mediaLabel.textContent = "Only items with media";
    media.append(mediaInput, mediaLabel);
    details.append(summary, viewFolderPicker(view.folder_ids), grid, media);
    row.append(head, details);
    container.append(row);
    return row;
  };

  const renderChannelViewEditor = (views = []) => {
    const container = $("feed-channel-views-editor");
    if (!container) return;
    container.replaceChildren();
    if (!views.length) {
      const empty = document.createElement("p");
      empty.className = "small muted";
      empty.id = "feed-channel-views-empty";
      empty.textContent = "No view filters yet.";
      container.append(empty);
      return;
    }
    views.forEach((view) => addChannelViewRow(view));
  };

  const collectChannelViews = () => {
    const container = $("feed-channel-views-editor");
    if (!container) return [];
    return [...container.querySelectorAll("[data-channel-view]")]
      .map((row) => {
        const field = (name) =>
          row.querySelector(`[data-view-field="${name}"]`);
        const text = (name) => String(field(name)?.value || "").trim();
        return {
          id: row.dataset.viewId || "",
          name: text("name"),
          source_labels: splitViewValues(text("source_labels")),
          exclude_source_labels: splitViewValues(
            text("exclude_source_labels")
          ),
          folder_ids: [
            ...row.querySelectorAll("[data-view-folder]:checked"),
          ].map((input) => input.value),
          include_tags: splitViewValues(text("include_tags")),
          exclude_tags: splitViewValues(text("exclude_tags")),
          include_keywords: splitViewValues(text("include_keywords")),
          exclude_keywords: splitViewValues(text("exclude_keywords")),
          include_authors: splitViewValues(text("include_authors")),
          exclude_authors: splitViewValues(text("exclude_authors")),
          include_domains: splitViewValues(text("include_domains")),
          exclude_domains: splitViewValues(text("exclude_domains")),
          languages: splitViewValues(text("languages")),
          media_only: Boolean(field("media_only")?.checked),
          max_age_hours: Number(text("max_age_hours")) || null,
        };
      })
      .filter((view) => view.name);
  };

  const openChannelModal = (channel = null, { focusSources = false } = {}) => {
    rememberModalFocus();
    state.editChannelId = channel?.id || null;
    setText("feed-channel-modal-eyebrow", channel ? "Edit channel" : "New channel");
    setText("feed-channel-modal-title", channel ? channel.name : "Add channel");
    const name = $("feed-channel-name");
    if (name) name.value = channel?.name || "";
    const sort = $("feed-channel-sort");
    if (sort) {
      const recommended = sort.querySelector('option[value="recommended"]');
      if (recommended) {
        recommended.disabled = state.meta?.features?.recommendations === false;
      }
      const requested =
        state.meta?.features?.recommendations === false && channel?.sort === "recommended"
          ? "new"
          : channel?.sort;
      sort.value = ["new", "recommended", "top"].includes(requested)
        ? requested
        : "new";
    }
    const maxAge = $("feed-channel-max-age");
    if (maxAge) maxAge.value = channel?.filter?.max_age_hours ?? "";
    renderChannelViewEditor(channel?.views || []);
    const enabled = $("feed-channel-enabled");
    if (enabled) enabled.checked = channel ? channel.enabled !== false : true;
    const hidden = $("feed-channel-hidden");
    if (hidden) hidden.checked = Boolean(channel?.hidden);
    const media = $("feed-channel-media");
    if (media) media.checked = Boolean(channel?.filter?.media_only);
    fillList("feed-channel-labels", channel?.filter?.labels);
    fillList("feed-channel-include-tags", channel?.filter?.include_tags);
    fillList("feed-channel-exclude-tags", channel?.filter?.exclude_tags);
    fillList("feed-channel-include-keywords", channel?.filter?.include_keywords);
    fillList("feed-channel-exclude-keywords", channel?.filter?.exclude_keywords);
    fillList("feed-channel-include-authors", channel?.filter?.include_authors);
    fillList("feed-channel-exclude-authors", channel?.filter?.exclude_authors);
    fillList("feed-channel-include-domains", channel?.filter?.include_domains);
    fillList("feed-channel-exclude-domains", channel?.filter?.exclude_domains);
    fillList("feed-channel-languages", channel?.filter?.languages);
    const allSources = $("feed-channel-all-sources");
    if (allSources) allSources.checked = !channel?.filter?.explicit_sources;
    renderChannelSourcePicker(channel?.source_ids || []);
    renderChannelFolderPicker(channel?.filter?.folder_ids || []);
    applyChannelSourceScope();
    const remove = $("feed-channel-delete");
    if (remove) remove.hidden = !channel;
    const status = $("feed-channel-status");
    if (status) {
      status.textContent = "";
      status.dataset.tone = "";
    }
    const modal = $("feed-channel-modal");
    if (modal) modal.hidden = false;
    updateChannelPreview();
    if (focusSources) {
      const sources = $("feed-channel-sources");
      sources?.scrollIntoView({ block: "nearest" });
      const first = sources?.querySelector(
        "input[type=checkbox]:not(:checked):not(:disabled)"
      );
      (first || $("feed-channel-name"))?.focus();
    } else {
      $("feed-channel-name")?.focus();
    }
  };

  const saveChannel = async (event) => {
    event.preventDefault();
    const name = String($("feed-channel-name")?.value || "").trim();
    const status = $("feed-channel-status");
    if (!name) {
      if (status) {
        status.textContent = "A channel name is required.";
        status.dataset.tone = "bad";
      }
      return;
    }
    const body = {
      name,
      filter: collectChannelFilter(),
      sort: $("feed-channel-sort")?.value || "new",
      source_ids: channelSourceIds(),
      enabled: Boolean($("feed-channel-enabled")?.checked),
      hidden: Boolean($("feed-channel-hidden")?.checked),
      views: collectChannelViews(),
    };
    try {
      if (status) {
        status.textContent = "Saving…";
        status.dataset.tone = "";
      }
      let saved;
      if (state.editChannelId) {
        saved = await api(
          "PATCH",
          `/api/v1/channels/${encodeURIComponent(state.editChannelId)}`,
          body
        );
      } else {
        saved = await api("POST", "/api/v1/channels", body);
      }
      closeModal("feed-channel-modal");
      if (state.selected || state.manageOpen) closeReader();
      state.channel = saved?.id || state.channel;
      state.channelViewId = null;
      state.source = null;
      await Promise.all([loadChannels(), loadStatus()]);
      await loadItems({ reset: true });
      showToast(state.editChannelId ? "Channel updated" : "Channel added");
      state.editChannelId = null;
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const deleteChannel = async (id) => {
    const channel = channelMeta(id);
    if (!channel) return;
    const confirmed = await showConfirm({
      title: "Delete channel?",
      message: `Delete the “${channel.name}” channel? Items and reading state are not deleted.`,
      confirmLabel: "Delete channel",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await api("DELETE", `/api/v1/channels/${encodeURIComponent(id)}`);
      if (state.channel === id) {
        if (state.selected) closeReader();
        state.channel = "for-you";
        state.source = null;
        await loadItems({ reset: true });
      }
      closeModal("feed-channel-modal");
      await loadChannels();
      showToast("Channel deleted");
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const moveChannel = async (id, delta) => {
    const custom = state.channels.filter((channel) => !channel.builtin);
    const index = custom.findIndex((channel) => channel.id === id);
    const next = index + delta;
    if (index < 0 || next < 0 || next >= custom.length) return;
    [custom[index], custom[next]] = [custom[next], custom[index]];
    try {
      await api("POST", "/api/v1/channels/reorder", {
        ids: custom.map((channel) => channel.id),
      });
      await loadChannels();
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const renderManageCredentials = () => {
    const container = $("feed-manage-credentials");
    if (!container) return;
    setText(
      "feed-manage-connections-count",
      state.credentials.length ? fmtNumber(state.credentials.length) : ""
    );
    if (!state.credentials.length) {
      const empty = document.createElement("p");
      empty.className = "small muted";
      empty.textContent = "No provider connections yet.";
      container.replaceChildren(empty);
      return;
    }
    container.replaceChildren(
      ...state.credentials.map((credential) => {
        const row = document.createElement("div");
        row.className = "feed-manage-credential";
        const info = document.createElement("div");
        const name = document.createElement("div");
        name.className = "feed-manage-credential-name";
        name.textContent = credential.name;
        const meta = document.createElement("p");
        meta.className = "feed-manage-credential-meta";
        const providerLabel =
          credential.provider === "youtube" ? "YouTube" : credential.provider;
        const authLabel =
          credential.provider === "youtube"
            ? "API key stored"
            : credential.has_token
              ? "token cached"
              : "not tested";
        const pieces = [
          providerLabel,
          `${fmtNumber(credential.source_count)} source${
            credential.source_count === 1 ? "" : "s"
          }`,
          authLabel,
        ];
        meta.textContent = pieces.join(" · ");
        info.append(name, meta);

        const actions = document.createElement("div");
        actions.className = "feed-manage-credential-actions";
        const test = document.createElement("button");
        test.type = "button";
        test.className = "button ghost";
        test.textContent = "Test";
        test.addEventListener("click", async () => {
          test.disabled = true;
          try {
            await api(
              "POST",
              `/api/v1/credentials/${encodeURIComponent(credential.id)}/test`
            );
            showToast("Connection works");
            await loadSources();
          } catch (error) {
            showToast(errorMessage(error), "bad");
          } finally {
            test.disabled = false;
          }
        });
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "button ghost";
        remove.textContent = "Delete";
        remove.addEventListener("click", async () => {
          const youtube = credential.provider === "youtube";
          const confirmed = await showConfirm({
            title: "Delete connection?",
            message: youtube
              ? `Delete “${credential.name}”? YouTube sources will fall back to the public feed and its 15-video limit.`
              : `Delete “${credential.name}”? Its cached token is removed. This is blocked while sources still use it.`,
            confirmLabel: "Delete connection",
            danger: true,
          });
          if (!confirmed) return;
          try {
            await api(
              "DELETE",
              `/api/v1/credentials/${encodeURIComponent(credential.id)}`
            );
            await loadSources();
            showToast("Connection deleted");
          } catch (error) {
            showToast(errorMessage(error), "bad");
          }
        });
        actions.append(test, remove);
        row.append(info, actions);
        return row;
      })
    );
  };

  const updateCredentialProviderFields = () => {
    const provider = $("feed-credential-provider")?.value || "twitch";
    const youtube = provider === "youtube";
    const clientIdField = $("feed-credential-client-id-field");
    const clientSecretField = $("feed-credential-client-secret-field");
    const apiKeyField = $("feed-credential-api-key-field");
    if (clientIdField) clientIdField.hidden = youtube;
    if (clientSecretField) clientSecretField.hidden = youtube;
    if (apiKeyField) apiKeyField.hidden = !youtube;
    const clientId = $("feed-credential-client-id");
    const clientSecret = $("feed-credential-client-secret");
    const apiKey = $("feed-credential-api-key");
    if (clientId) clientId.required = !youtube;
    if (clientSecret) clientSecret.required = !youtube;
    if (apiKey) apiKey.required = youtube;
    const name = $("feed-credential-name");
    if (name) {
      name.placeholder = youtube ? "My YouTube API key" : "My Twitch app";
    }
    const help = $("feed-credential-help");
    if (help) {
      help.textContent = youtube
        ? "Create an API key in Google Cloud Console with the YouTube Data API v3 enabled. YouTube sources use it automatically and fetch upload history instead of only the latest 15 videos."
        : "Create a Twitch application at dev.twitch.tv/console/apps. The app only needs a client-credentials token; no redirect URL is required for Feed.";
    }
  };

  const openCredentialModal = () => {
    rememberModalFocus();
    const form = $("feed-credential-form");
    form?.reset();
    const provider = $("feed-credential-provider");
    if (provider) provider.value = "twitch";
    updateCredentialProviderFields();
    const status = $("feed-credential-status");
    if (status) {
      status.textContent = "";
      status.dataset.tone = "";
    }
    const modal = $("feed-credential-modal");
    if (modal) modal.hidden = false;
    $("feed-credential-name")?.focus();
  };

  const saveCredential = async (event) => {
    event.preventDefault();
    const status = $("feed-credential-status");
    const provider = $("feed-credential-provider")?.value || "twitch";
    const name = String($("feed-credential-name")?.value || "").trim();
    const clientId = String($("feed-credential-client-id")?.value || "").trim();
    const clientSecret = String(
      $("feed-credential-client-secret")?.value || ""
    ).trim();
    const apiKey = String($("feed-credential-api-key")?.value || "").trim();
    if (!name) {
      if (status) {
        status.textContent = "A connection name is required.";
        status.dataset.tone = "bad";
      }
      return;
    }
    if (provider === "youtube" && !apiKey) {
      if (status) {
        status.textContent = "The YouTube API key is required.";
        status.dataset.tone = "bad";
      }
      return;
    }
    if (provider !== "youtube" && (!clientId || !clientSecret)) {
      if (status) {
        status.textContent = "Name, Client ID, and Client Secret are required.";
        status.dataset.tone = "bad";
      }
      return;
    }
    try {
      if (status) {
        status.textContent = "Saving…";
        status.dataset.tone = "";
      }
      await api("POST", "/api/v1/credentials", {
        provider,
        name,
        secret:
          provider === "youtube"
            ? { api_key: apiKey }
            : { client_id: clientId, client_secret: clientSecret },
      });
      closeModal("feed-credential-modal");
      await loadSources();
      showToast("Connection added");
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
    }
  };

  const renderManageChannels = () => {
    const container = $("feed-manage-channels");
    if (!container) return;
    const custom = state.channels.filter((channel) => !channel.builtin);
    setText(
      "feed-manage-channels-count",
      custom.length ? fmtNumber(custom.length) : ""
    );
    if (!custom.length) {
      const empty = document.createElement("p");
      empty.className = "small muted";
      empty.textContent = "No custom channels yet. Add one to combine sources and filters.";
      container.replaceChildren(empty);
      return;
    }
    container.replaceChildren(
      ...custom.map((channel, index) => {
        const row = document.createElement("div");
        row.className = "feed-manage-channel";
        row.dataset.hidden = String(Boolean(channel.hidden));
        const info = document.createElement("div");
        const name = document.createElement("div");
        name.className = "feed-manage-channel-name";
        name.textContent = channel.name;
        const meta = document.createElement("p");
        meta.className = "feed-manage-channel-meta";
        const pieces = [
          channel.sort === "top"
            ? "top"
            : channel.sort === "recommended"
              ? "recommended"
              : "newest",
          channel.enabled === false ? "paused" : "enabled",
          `${fmtNumber(channel.total_count)} items`,
        ];
        if (channel.hidden) pieces.push("hidden");
        if (channel.source_ids?.length) {
          pieces.push(`${channel.source_ids.length} source${channel.source_ids.length === 1 ? "" : "s"}`);
        } else if (channel.filter?.explicit_sources) {
          pieces.push("no sources selected");
        } else {
          pieces.push("all sources");
        }
        meta.textContent = pieces.join(" · ");
        info.append(name, meta);

        const actions = document.createElement("div");
        actions.className = "feed-manage-channel-actions";
        const up = document.createElement("button");
        up.type = "button";
        up.className = "button ghost feed-channel-order";
        up.textContent = "↑";
        up.title = "Move up";
        up.disabled = index === 0;
        up.addEventListener("click", () => moveChannel(channel.id, -1));
        const down = document.createElement("button");
        down.type = "button";
        down.className = "button ghost feed-channel-order";
        down.textContent = "↓";
        down.title = "Move down";
        down.disabled = index === custom.length - 1;
        down.addEventListener("click", () => moveChannel(channel.id, 1));
        const edit = document.createElement("button");
        edit.type = "button";
        edit.className = "button ghost";
        edit.textContent = "Edit";
        edit.addEventListener("click", () => {
          openChannelModal(channel);
        });
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "button ghost";
        remove.textContent = "Delete";
        remove.addEventListener("click", () => deleteChannel(channel.id));
        actions.append(up, down, edit, remove);
        row.append(info, actions);
        return row;
      })
    );
  };

  const configSourceNote = (source) => {
    const pieces = [(source.template || source.kind), `${fmtNumber(source.item_count)} items`];
    const path = folderPath(source.folder_id);
    if (path) pieces.push(path);
    if (source.hidden) pieces.push("hidden");
    return pieces.join(" · ");
  };

  const configChannelNote = (channel) => {
    const pieces = [];
    pieces.push(
      channel.filter?.explicit_sources
        ? `${fmtNumber(channel.source_ids?.length || 0)} source${
            (channel.source_ids?.length || 0) === 1 ? "" : "s"
          }`
        : "all sources"
    );
    pieces.push(`${fmtNumber(channel.total_count)} items`);
    if (channel.views?.length) {
      pieces.push(`${fmtNumber(channel.views.length)} view${channel.views.length === 1 ? "" : "s"}`);
    }
    if (channel.hidden) pieces.push("hidden");
    return pieces.join(" · ");
  };

  const updateExportConfigCount = () => {
    const inputs = [
      ...document.querySelectorAll(
        "#feed-export-sources input[type=checkbox], #feed-export-channels input[type=checkbox]"
      ),
    ];
    const checked = inputs.filter((input) => input.checked).length;
    setText("feed-export-count", `${fmtNumber(checked)} selected`);
  };

  const renderExportConfig = () => {
    const sources = $("feed-export-sources");
    const channels = $("feed-export-channels");
    if (!sources || !channels) return;
    sources.replaceChildren(
      ...state.sources.map((source) => {
        const label = document.createElement("label");
        label.className = "feed-config-item";
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = source.id;
        input.dataset.exportSource = "true";
        const text = document.createElement("span");
        const name = document.createElement("span");
        name.className = "feed-config-name";
        name.textContent = source.name;
        const note = document.createElement("span");
        note.className = "feed-config-note";
        note.textContent = configSourceNote(source);
        text.append(name, note);
        label.append(input, text);
        return label;
      })
    );
    if (!state.sources.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No feeds configured.";
      sources.replaceChildren(empty);
    }
    const custom = state.channels.filter((channel) => !channel.builtin);
    channels.replaceChildren(
      ...custom.map((channel) => {
        const label = document.createElement("label");
        label.className = "feed-config-item";
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = channel.id;
        input.dataset.exportChannel = "true";
        const text = document.createElement("span");
        const name = document.createElement("span");
        name.className = "feed-config-name";
        name.textContent = channel.name;
        const note = document.createElement("span");
        note.className = "feed-config-note";
        note.textContent = configChannelNote(channel);
        text.append(name, note);
        label.append(input, text);
        return label;
      })
    );
    if (!custom.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No custom channels.";
      channels.replaceChildren(empty);
    }
    updateExportConfigCount();
  };

  const openExportConfig = () => {
    rememberModalFocus();
    renderExportConfig();
    setText("feed-export-status", "");
    const preview = $("feed-export-preview");
    if (preview) {
      preview.hidden = true;
      preview.value = "";
    }
    const copy = $("feed-export-copy");
    if (copy) copy.hidden = true;
    const modal = $("feed-export-modal");
    if (modal) modal.hidden = false;
  };

  const exportConfig = async () => {
    const sourceIds = [
      ...document.querySelectorAll("#feed-export-sources input:checked"),
    ].map((input) => input.value);
    const channelIds = [
      ...document.querySelectorAll("#feed-export-channels input:checked"),
    ].map((input) => input.value);
    const status = $("feed-export-status");
    if (!sourceIds.length && !channelIds.length) {
      if (status) status.textContent = "Select at least one feed or channel.";
      return;
    }
    const run = $("feed-export-run");
    if (run) run.disabled = true;
    try {
      if (status) status.textContent = "Building JSON…";
      const result = await api("POST", "/api/v1/config/export", {
        source_ids: sourceIds,
        channel_ids: channelIds,
      });
      let downloaded = false;
      try {
        if (typeof window.orqella?.download === "function") {
          await window.orqella.download({
            path: `/api/v1/config/exports/${encodeURIComponent(result.id)}`,
            filename: result.filename,
          });
          downloaded = true;
        }
      } catch {
        downloaded = false;
      }
      if (!downloaded) {
        const preview = $("feed-export-preview");
        if (preview) {
          preview.value = result.content || "";
          preview.hidden = false;
        }
        const copy = $("feed-export-copy");
        if (copy) copy.hidden = false;
        if (status) {
          status.textContent =
            "Download unavailable. Approve Downloads for Feed in Settings → Modules, or copy the JSON below.";
          status.dataset.tone = "bad";
        }
        showToast("Config built; download needs the Downloads permission", "bad");
      } else {
        showToast("Config downloaded");
        closeModal("feed-export-modal");
      }
    } catch (error) {
      if (status) status.textContent = errorMessage(error);
      showToast(errorMessage(error), "bad");
    } finally {
      if (run) run.disabled = false;
    }
  };

  const updateImportConfigCount = () => {
    const sources = [
      ...document.querySelectorAll("#feed-config-import-sources input:checked"),
    ].length;
    const channels = [
      ...document.querySelectorAll("#feed-config-import-channels input:checked"),
    ].length;
    setText(
      "feed-config-import-count",
      `${fmtNumber(sources)} feed${sources === 1 ? "" : "s"} · ${fmtNumber(
        channels
      )} channel${channels === 1 ? "" : "s"}`
    );
    const run = $("feed-config-import-run");
    if (run) run.disabled = sources + channels === 0;
  };

  const renderImportConfig = (inspected) => {
    const sources = $("feed-config-import-sources");
    const channels = $("feed-config-import-channels");
    if (!sources || !channels) return;
    sources.replaceChildren(
      ...inspected.sources.map((source) => {
        const label = document.createElement("label");
        label.className = "feed-config-item";
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = source.key;
        input.dataset.importSource = "true";
        input.checked = !source.error;
        input.disabled = Boolean(source.error);
        const text = document.createElement("span");
        const name = document.createElement("span");
        name.className = "feed-config-name";
        name.textContent = source.name || (source.template || source.kind);
        const note = document.createElement("span");
        note.className = "feed-config-note";
        note.dataset.tone = source.error ? "bad" : "";
        note.textContent = source.error
          ? source.error
          : [
              (source.template || source.kind),
              source.duplicate ? "already present" : "new",
              source.folder?.length ? source.folder.join(" / ") : null,
              source.hidden ? "hidden" : null,
            ]
              .filter(Boolean)
              .join(" · ");
        text.append(name, note);
        label.append(input, text);
        return label;
      })
    );
    if (!inspected.sources.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No feeds in this file.";
      sources.replaceChildren(empty);
    }
    channels.replaceChildren(
      ...inspected.channels.map((channel) => {
        const label = document.createElement("label");
        label.className = "feed-config-item";
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = channel.key;
        input.dataset.importChannel = "true";
        input.dataset.sourceKeys = JSON.stringify(channel.source_keys || []);
        input.dataset.allSources = String(Boolean(channel.all_sources));
        input.checked = !channel.error;
        input.disabled = Boolean(channel.error);
        const text = document.createElement("span");
        const name = document.createElement("span");
        name.className = "feed-config-name";
        name.textContent = channel.name;
        const note = document.createElement("span");
        note.className = "feed-config-note";
        note.dataset.tone = channel.error ? "bad" : "";
        note.textContent = channel.error
          ? channel.error
          : [
              channel.all_sources
                ? "all sources"
                : `${channel.source_keys.length} source${
                    channel.source_keys.length === 1 ? "" : "s"
                  }`,
              channel.views
                ? `${fmtNumber(channel.views)} view${channel.views === 1 ? "" : "s"}`
                : null,
              channel.duplicate_name ? "name exists" : null,
              channel.hidden ? "hidden" : null,
            ]
              .filter(Boolean)
              .join(" · ");
        text.append(name, note);
        label.append(input, text);
        return label;
      })
    );
    if (!inspected.channels.length) {
      const empty = document.createElement("p");
      empty.className = "feed-check-list-empty";
      empty.textContent = "No channels in this file.";
      channels.replaceChildren(empty);
    }
    const preview = $("feed-config-import-preview");
    if (preview) preview.hidden = false;
    updateImportConfigCount();
  };

  const loadImportConfig = async ({ content = null, url = null } = {}) => {
    const status = $("feed-config-import-status");
    try {
      if (status) {
        status.textContent = "Reading config…";
        status.dataset.tone = "";
      }
      const inspected = await api("POST", "/api/v1/config/inspect", {
        content,
        url,
      });
      state.configImport = { content: inspected.content };
      renderImportConfig(inspected);
      if (status) {
        status.textContent = inspected.errors?.length
          ? `${inspected.errors.length} item(s) need attention.`
          : "Config loaded.";
        status.dataset.tone = inspected.errors?.length ? "bad" : "";
      }
    } catch (error) {
      state.configImport = null;
      const preview = $("feed-config-import-preview");
      if (preview) preview.hidden = true;
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
      showToast(errorMessage(error), "bad");
    }
  };

  const openImportConfig = () => {
    rememberModalFocus();
    state.configImport = null;
    const status = $("feed-config-import-status");
    if (status) {
      status.textContent = "";
      status.dataset.tone = "";
    }
    const preview = $("feed-config-import-preview");
    if (preview) preview.hidden = true;
    const file = $("feed-config-import-file");
    if (file) file.value = "";
    const url = $("feed-config-import-url");
    if (url) url.value = "";
    const run = $("feed-config-import-run");
    if (run) run.disabled = true;
    const modal = $("feed-import-modal");
    if (modal) modal.hidden = false;
  };

  const importConfig = async () => {
    if (!state.configImport?.content) return;
    const sourceKeys = [
      ...document.querySelectorAll("#feed-config-import-sources input:checked"),
    ].map((input) => input.value);
    const channelKeys = [
      ...document.querySelectorAll("#feed-config-import-channels input:checked"),
    ].map((input) => input.value);
    const status = $("feed-config-import-status");
    if (!sourceKeys.length && !channelKeys.length) {
      if (status) status.textContent = "Select at least one feed or channel.";
      return;
    }
    const run = $("feed-config-import-run");
    if (run) run.disabled = true;
    try {
      if (status) {
        status.textContent = "Importing…";
        status.dataset.tone = "";
      }
      const result = await api("POST", "/api/v1/config/import", {
        content: state.configImport.content,
        source_keys: sourceKeys,
        channel_keys: channelKeys,
      });
      closeModal("feed-import-modal");
      await Promise.all([
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
      const pieces = [
        `${result?.imported_sources ?? 0} feed${
          (result?.imported_sources ?? 0) === 1 ? "" : "s"
        }`,
        `${result?.imported_channels ?? 0} channel${
          (result?.imported_channels ?? 0) === 1 ? "" : "s"
        }`,
      ];
      showToast(`Imported ${pieces.join(" and ")}`, result?.errors?.length ? "bad" : "ok");
      if (result?.errors?.length) {
        setText("feed-maintenance-status", result.errors.join(" · "));
      }
    } catch (error) {
      if (status) {
        status.textContent = errorMessage(error);
        status.dataset.tone = "bad";
      }
      showToast(errorMessage(error), "bad");
    } finally {
      if (run) run.disabled = false;
    }
  };

  const exportSources = async (format) => {
    try {
      const result = await api("GET", `/api/v1/export?format=${format}`);
      const text = $("feed-opml-text");
      if (text) text.value = result?.content || "";
      try {
        await navigator.clipboard.writeText(result?.content || "");
        showToast(`${format.toUpperCase()} copied`);
      } catch {
        showToast(`${format.toUpperCase()} ready below`);
      }
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const importSources = async (file) => {
    if (!file) return;
    const content = await file.text();
    try {
      const result = await api("POST", "/api/v1/import", { content });
      await Promise.all([loadSources(), loadChannels(), loadItems({ reset: true }), loadStatus()]);
      const errors = result?.errors?.length || 0;
      showToast(
        `Imported ${result?.imported ?? 0}, skipped ${result?.skipped ?? 0}${
          errors ? `, ${errors} errors` : ""
        }`,
        errors ? "bad" : "ok"
      );
      if (errors) {
        setText("feed-maintenance-status", result.errors.join(" · "));
      }
    } catch (error) {
      showToast(errorMessage(error), "bad");
    }
  };

  const createBackup = async () => {
    const status = $("feed-maintenance-status");
    try {
      const result = await api("POST", "/api/v1/maintenance/backup");
      const megabytes = ((result?.bytes || 0) / (1024 * 1024)).toFixed(2);
      if (status) status.textContent = `Backup: ${result?.path} (${megabytes} MB)`;
      showToast("Backup created");
    } catch (error) {
      if (status) status.textContent = errorMessage(error);
      showToast(errorMessage(error), "bad");
    }
  };

  const pruneNow = async () => {
    const retention = state.status?.config?.retention_days;
    const limit = state.status?.config?.db_size_limit_bytes || 0;
    const confirmed = await showConfirm({
      title: "Prune now?",
      message: `Remove items past each source's retention limit (module default ${
        retention ?? "configured"
      } days; source overrides apply)${
        limit ? " and prune the oldest unsaved items to the database size limit" : ""
      }? Saved items are kept.`,
      confirmLabel: "Prune now",
      danger: true,
    });
    if (!confirmed) return;
    const status = $("feed-maintenance-status");
    try {
      const result = await api("POST", "/api/v1/maintenance/prune");
      const sizeDeleted = Number(result?.size_deleted) || 0;
      const mediaCleared = Number(result?.size_media_cleared) || 0;
      let message = `Removed ${result?.removed ?? 0} expired items`;
      if (sizeDeleted) message += ` and ${sizeDeleted} for the size limit`;
      if (mediaCleared) message += `; cleared ${mediaCleared} cached images`;
      if (status) {
        status.textContent = result?.over_limit
          ? `${message}. Database is still over its size limit.`
          : `${message}.`;
        status.dataset.tone = result?.over_limit ? "bad" : "";
      }
      if (state.selected) closeReader();
      await Promise.all([
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
      updateMaintenanceDescription();
      showToast(
        result?.over_limit
          ? "Pruned, but the database is still over its limit"
          : "Prune complete",
        result?.over_limit ? "bad" : "ok"
      );
    } catch (error) {
      if (status) status.textContent = errorMessage(error);
      showToast(errorMessage(error), "bad");
    }
  };

  const updateMaintenanceDescription = () => {
    const description = $("feed-maintenance-description");
    const warning = $("feed-size-warning");
    if (!description) return;
    const storage = state.status?.storage || {};
    const config = state.status?.config || {};
    const retention = config.retention_days;
    const limit = Number(config.db_size_limit_bytes) || 0;
    const total = (Number(storage.db_bytes) || 0) + (Number(storage.wal_bytes) || 0);
    const savedBytes = Number(storage.saved_bytes) || 0;
    const parts = [];
    if (retention) parts.push(`retention default ${retention} days (source overrides apply)`);
    parts.push(
      limit
        ? `database ${fmtBytes(total)} of ${fmtBytes(limit)}`
        : `database ${fmtBytes(total)}, no size limit`
    );
    parts.push("saved items are never pruned");
    description.textContent = `Create a consistent SQLite backup. ${parts.join(" · ")}.`;
    if (!warning) return;
    if (limit && total > limit) {
      warning.hidden = false;
      warning.dataset.tone = savedBytes >= limit ? "bad" : "";
      warning.textContent =
        savedBytes >= limit
          ? `Saved items account for about ${fmtBytes(
              savedBytes
            )} of stored text, at or above the ${fmtBytes(
              limit
            )} limit. Saved items are never deleted; remove some or increase the database size limit.`
          : `The database is over its ${fmtBytes(
              limit
            )} limit. Feed prunes the oldest unsaved items automatically; run Prune now to do it immediately.`;
    } else {
      warning.hidden = true;
      warning.textContent = "";
      warning.dataset.tone = "";
    }
  };

  const READER_WIDTH_KEY = "feed.reader_width";
  const RAIL_WIDTH_KEY = "feed.rail_width";
  const SHOW_HIDDEN_SOURCES_KEY = "feed.show_hidden_sources";
  const BLUR_SENSITIVE_KEY = "feed.blur_sensitive_thumbnails";
  const SOURCES_EXPANDED_KEY = "feed.sources_expanded";
  const COLLAPSED_FOLDERS_KEY = "feed.collapsed_folders";

  const applySourcesExpanded = () => {
    const section = $("feed-source-section");
    const list = $("feed-source-list");
    const toggle = $("feed-sources-toggle");
    const app = $("feed-app");
    if (section) section.dataset.collapsed = String(!state.sourcesExpanded);
    if (list) list.hidden = !state.sourcesExpanded;
    if (toggle) toggle.setAttribute("aria-expanded", String(state.sourcesExpanded));
    if (app) app.dataset.sourcesExpanded = String(state.sourcesExpanded);
  };

  const saveSourcesExpanded = () => {
    window.orqella
      .call("storage.set", {
        key: SOURCES_EXPANDED_KEY,
        value: state.sourcesExpanded,
      })
      .catch(() => {});
  };

  const loadSourcesExpanded = async () => {
    try {
      const value = await window.orqella.call("storage.get", {
        key: SOURCES_EXPANDED_KEY,
      });
      state.sourcesExpanded = value === true;
    } catch {
      state.sourcesExpanded = false;
    }
    applySourcesExpanded();
  };

  const saveCollapsedFolders = () => {
    window.orqella
      .call("storage.set", {
        key: COLLAPSED_FOLDERS_KEY,
        value: [...state.collapsedFolders],
      })
      .catch(() => {});
  };

  const loadCollapsedFolders = async () => {
    try {
      const value = await window.orqella.call("storage.get", {
        key: COLLAPSED_FOLDERS_KEY,
      });
      state.collapsedFolders = new Set(
        Array.isArray(value) ? value.filter((id) => typeof id === "string") : []
      );
    } catch {
      state.collapsedFolders = new Set();
    }
  };

  const saveShowHiddenSources = () => {
    window.orqella
      .call("storage.set", {
        key: SHOW_HIDDEN_SOURCES_KEY,
        value: state.showHiddenSources,
      })
      .catch(() => {});
  };

  const saveBlurSensitive = () => {
    window.orqella
      .call("storage.set", {
        key: BLUR_SENSITIVE_KEY,
        value: state.blurSensitiveThumbnails,
      })
      .catch(() => {});
  };

  const loadBlurSensitive = async () => {
    try {
      const value = await window.orqella.call("storage.get", {
        key: BLUR_SENSITIVE_KEY,
      });
      if (typeof value === "boolean") state.blurSensitiveThumbnails = value;
    } catch {
      state.blurSensitiveThumbnails = true;
    }
    const toggle = $("feed-blur-sensitive");
    if (toggle) toggle.checked = state.blurSensitiveThumbnails;
  };

  const loadShowHiddenSources = async () => {
    try {
      const value = await window.orqella.call("storage.get", {
        key: SHOW_HIDDEN_SOURCES_KEY,
      });
      state.showHiddenSources = value === true;
    } catch {
      state.showHiddenSources = false;
    }
    const toggle = $("feed-show-hidden-sources");
    if (toggle) toggle.checked = state.showHiddenSources;
  };

  const clampRailWidth = (width) => {
    const maximum = Math.max(
      180,
      Math.min(420, window.innerWidth - 520)
    );
    return Math.max(180, Math.min(maximum, Math.round(Number(width) || 238)));
  };

  const applyRailWidth = (width) => {
    const clamped = clampRailWidth(width);
    state.railWidth = clamped;
    document.documentElement.style.setProperty(
      "--feed-rail-width",
      `${clamped}px`
    );
    const splitter = $("feed-rail-splitter");
    if (splitter) {
      splitter.setAttribute("aria-valuenow", String(clamped));
      splitter.setAttribute(
        "aria-valuemax",
        String(
          Math.max(180, Math.min(420, window.innerWidth - 520))
        )
      );
    }
    applyReaderWidth(state.readerWidth);
  };

  const saveRailWidth = () => {
    window.clearTimeout(saveRailWidth.timer);
    saveRailWidth.timer = window.setTimeout(() => {
      window.orqella
        .call("storage.set", { key: RAIL_WIDTH_KEY, value: state.railWidth })
        .catch(() => {});
    }, 250);
  };

  const loadRailWidth = async () => {
    try {
      const value = await window.orqella.call("storage.get", {
        key: RAIL_WIDTH_KEY,
      });
      const width = Number(value);
      if (Number.isFinite(width) && width > 0) applyRailWidth(width);
    } catch {
      // Storage is optional; the default width still works.
    }
  };

  const startRailSplitterDrag = (event) => {
    if (event.button !== undefined && event.button !== 0) return;
    event.preventDefault();
    const splitter = $("feed-rail-splitter");
    if (!splitter) return;
    splitter.dataset.dragging = "true";
    document.body.classList.add("feed-resizing");
    const move = (moveEvent) => applyRailWidth(moveEvent.clientX);
    const stop = () => {
      splitter.dataset.dragging = "false";
      document.body.classList.remove("feed-resizing");
      window.removeEventListener("pointermove", move);
      saveRailWidth();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop, { once: true });
    window.addEventListener("pointercancel", stop, { once: true });
  };

  const handleRailSplitterKey = (event) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    applyRailWidth(state.railWidth + (event.key === "ArrowLeft" ? -20 : 20));
    saveRailWidth();
  };

  const clampReaderWidth = (width) => {
    const available = window.innerWidth - state.railWidth - 267;
    const maximum = Math.max(360, Math.min(900, available));
    return Math.max(320, Math.min(maximum, Math.round(Number(width) || 460)));
  };

  const applyReaderWidth = (width) => {
    const clamped = clampReaderWidth(width);
    state.readerWidth = clamped;
    document.documentElement.style.setProperty("--feed-reader-width", `${clamped}px`);
    const splitter = $("feed-splitter");
    if (splitter) {
      splitter.setAttribute("aria-valuenow", String(clamped));
      const available = window.innerWidth - state.railWidth - 267;
      splitter.setAttribute(
        "aria-valuemax",
        String(Math.max(360, Math.min(900, available)))
      );
    }
  };

  const saveReaderWidth = () => {
    window.clearTimeout(saveReaderWidth.timer);
    saveReaderWidth.timer = window.setTimeout(() => {
      window.orqella
        .call("storage.set", { key: READER_WIDTH_KEY, value: state.readerWidth })
        .catch(() => {});
    }, 250);
  };

  const loadReaderWidth = async () => {
    try {
      const value = await window.orqella.call("storage.get", { key: READER_WIDTH_KEY });
      const width = Number(value);
      if (Number.isFinite(width) && width > 0) applyReaderWidth(width);
    } catch {
      // Storage is optional; the default width still works.
    }
  };

  const startSplitterDrag = (event) => {
    if (event.button !== undefined && event.button !== 0) return;
    event.preventDefault();
    const splitter = $("feed-splitter");
    if (!splitter) return;
    splitter.dataset.dragging = "true";
    document.body.classList.add("feed-resizing");
    const move = (moveEvent) => {
      applyReaderWidth(window.innerWidth - moveEvent.clientX - 7);
    };
    const stop = () => {
      splitter.dataset.dragging = "false";
      document.body.classList.remove("feed-resizing");
      window.removeEventListener("pointermove", move);
      saveReaderWidth();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop, { once: true });
    window.addEventListener("pointercancel", stop, { once: true });
  };

  const handleSplitterKey = (event) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    applyReaderWidth(state.readerWidth + (event.key === "ArrowLeft" ? 40 : -40));
    saveReaderWidth();
  };

  const wireEvents = () => {
    $("feed-add-channel")?.addEventListener("click", () => openChannelModal());
    $("feed-manage-add-channel")?.addEventListener("click", () => {
      openChannelModal();
    });
    $("feed-channel-form")?.addEventListener("submit", saveChannel);
    $("feed-channel-form")?.addEventListener("input", updateChannelPreview);
    $("feed-channel-form")?.addEventListener("change", updateChannelPreview);
    $("feed-channel-all-sources")?.addEventListener("change", () => {
      applyChannelSourceScope();
      updateChannelPreview();
    });
    $("feed-channel-add-view")?.addEventListener("click", () => {
      const row = addChannelViewRow();
      row?.querySelector('[data-view-field="name"]')?.focus();
    });
    $("feed-channel-delete")?.addEventListener("click", () => {
      if (state.editChannelId) deleteChannel(state.editChannelId);
    });
    $("feed-channel-menu-configure")?.addEventListener("click", () => {
      const channel = channelMeta(state.channelMenuId);
      closeChannelMenu({ restoreFocus: false });
      if (channel) openChannelModal(channel);
    });
    $("feed-channel-menu")?.addEventListener("focusout", (event) => {
      const menu = $("feed-channel-menu");
      if (menu && !menu.contains(event.relatedTarget)) {
        closeChannelMenu({ restoreFocus: false });
      }
    });
    $("feed-folder-menu-rename")?.addEventListener("click", () => {
      const folder = state.folders.find(
        (entry) => entry.id === state.folderMenuId
      );
      closeFolderMenu({ restoreFocus: false });
      if (folder) openFolderModal(folder);
    });
    $("feed-folder-menu-hidden")?.addEventListener("click", async () => {
      const folder = state.folders.find(
        (entry) => entry.id === state.folderMenuId
      );
      closeFolderMenu({ restoreFocus: false });
      if (folder) await setFolderHidden(folder.id, !folder.hidden);
    });
    $("feed-folder-menu-delete")?.addEventListener("click", async () => {
      const id = state.folderMenuId;
      closeFolderMenu({ restoreFocus: false });
      if (id) await deleteFolder(id);
    });
    $("feed-folder-menu")?.addEventListener("focusout", (event) => {
      const menu = $("feed-folder-menu");
      if (menu && !menu.contains(event.relatedTarget)) {
        closeFolderMenu({ restoreFocus: false });
      }
    });

    $("feed-add-source")?.addEventListener("click", (event) => {
      event.stopPropagation();
      if ($("feed-add-menu")?.hidden === false) closeAddMenu({ restoreFocus: true });
      else openAddMenu();
    });
    $("feed-add-menu-source")?.addEventListener("click", () => {
      closeAddMenu();
      openSourceModal();
    });
    $("feed-add-menu-folder")?.addEventListener("click", () => {
      closeAddMenu();
      openFolderModal();
    });
    $("feed-manage-add-credential")?.addEventListener("click", () => {
      openCredentialModal();
    });
    $("feed-credential-form")?.addEventListener("submit", saveCredential);
    $("feed-credential-provider")?.addEventListener(
      "change",
      updateCredentialProviderFields
    );
    $("feed-manage-add-folder")?.addEventListener("click", () => {
      openFolderModal();
    });
    $("feed-manage-expand")?.addEventListener("click", () => {
      const ids = state.folders.map((folder) => folder.id);
      const allExpanded =
        ids.length > 0 && ids.every((id) => state.manageExpandedFolders.has(id));
      state.manageExpandedFolders = allExpanded ? new Set() : new Set(ids);
      renderManageSources();
    });
    $("feed-folder-form")?.addEventListener("submit", saveFolder);
    $("feed-folder-delete")?.addEventListener("click", () => {
      if (state.editFolderId) deleteFolder(state.editFolderId);
    });
    $("feed-manage")?.addEventListener("click", () => {
      if (state.manageOpen) closeReader();
      else openManage();
    });
    $("feed-empty-add")?.addEventListener("click", () => {
      const channel = channelMeta();
      if (channel && !channel.builtin) {
        openChannelModal(channel, { focusSources: true });
      } else {
        openSourceModal();
      }
    });
    $("feed-empty-manage")?.addEventListener("click", openManage);
    $("feed-empty-edit-channel")?.addEventListener("click", () => {
      const channel = channelMeta();
      if (channel) openChannelModal(channel);
    });
    $("feed-manage-add")?.addEventListener("click", () => {
      openSourceModal();
    });
    $("feed-ai-run")?.addEventListener("click", runFeedAi);
    $("feed-refresh")?.addEventListener("click", refreshAll);
    $("feed-auto-refresh")?.addEventListener("click", async () => {
      const current = state.status?.scheduler?.auto_refresh !== false;
      try {
        const result = await api("POST", "/api/v1/scheduler/auto", {
          enabled: !current,
        });
        if (state.status?.scheduler) {
          state.status.scheduler.auto_refresh = Boolean(result?.enabled);
        }
        updateAutoRefreshButton();
        showToast(
          result?.enabled ? "Automatic refresh resumed" : "Automatic refresh paused"
        );
        loadStatus();
      } catch (error) {
        showToast(errorMessage(error), "bad");
      }
    });
    $("feed-manage-refresh")?.addEventListener("click", refreshAll);
    $("feed-hidden-refresh")?.addEventListener("click", loadHiddenItems);
    $("feed-show-hidden-sources")?.addEventListener("change", async (event) => {
      state.showHiddenSources = Boolean(event.target.checked);
      saveShowHiddenSources();
      if (!state.showHiddenSources) {
        const current = state.sources.find((source) => source.id === state.source);
        if (current?.hidden) {
          state.source = null;
          state.channel = "all";
        }
      }
      renderSources();
      updateHeader();
      await Promise.all([
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
    });
    $("feed-blur-sensitive")?.addEventListener("change", (event) => {
      state.blurSensitiveThumbnails = Boolean(event.target.checked);
      saveBlurSensitive();
      renderList();
    });
    document.addEventListener("contextmenu", (event) => {
      if (event.target instanceof HTMLImageElement) event.preventDefault();
    });
    $("feed-rank-reset")?.addEventListener("click", resetRank);
    $("feed-source-menu")?.addEventListener("focusout", (event) => {
      const menu = $("feed-source-menu");
      if (menu && !menu.contains(event.relatedTarget)) {
        closeSourceMenu({ restoreFocus: false });
      }
    });
    $("feed-source-menu-edit")?.addEventListener("click", () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      closeSourceMenu({ restoreFocus: false });
      if (source) openSourceModal(source);
    });
    $("feed-source-menu-refresh")?.addEventListener("click", () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      if (source) refreshSourceOnly(source);
      else closeSourceMenu();
    });
    $("feed-source-menu-older")?.addEventListener("click", () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      if (source) fetchOlderSource(source);
      else closeSourceMenu();
    });
    $("feed-source-menu-duplicate")?.addEventListener("click", () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      closeSourceMenu({ restoreFocus: false });
      if (source) openSourceModal(source, { duplicate: true });
    });
    $("feed-source-menu-delete")?.addEventListener("click", () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      closeSourceMenu({ restoreFocus: false });
      if (source) deleteSource(source);
    });
    $("feed-source-menu-enabled")?.addEventListener("click", async () => {
      const source = state.sources.find((entry) => entry.id === state.sourceMenuId);
      closeSourceMenu({ restoreFocus: false });
      if (!source) return;
      try {
        await api("PATCH", `/api/v1/sources/${encodeURIComponent(source.id)}`, {
          enabled: !source.enabled,
        });
        await Promise.all([
          loadSources(),
          loadChannels(),
          loadItems({ reset: true }),
          loadStatus(),
        ]);
        showToast(
          source.enabled ? "Scheduled refresh paused" : "Scheduled refresh resumed"
        );
      } catch (error) {
        showToast(errorMessage(error), "bad");
      }
    });
    $("feed-source-menu-add")?.addEventListener("pointerenter", () => {
      setSourceSubmenu("channels", true);
    });
    $("feed-source-menu-add")?.addEventListener("click", () => {
      setSourceSubmenu("channels", true);
    });
    $("feed-source-menu-move")?.addEventListener("pointerenter", () => {
      setSourceSubmenu("folders", true);
    });
    $("feed-source-menu-move")?.addEventListener("click", () => {
      setSourceSubmenu("folders", true);
    });
    $("feed-sources-toggle")?.addEventListener("click", () => {
      state.sourcesExpanded = !state.sourcesExpanded;
      saveSourcesExpanded();
      applySourcesExpanded();
    });
    document.addEventListener("pointerdown", (event) => {
      const menu = $("feed-source-menu");
      if (menu && !menu.hidden && !menu.contains(event.target)) {
        closeSourceMenu();
      }
      const addMenu = $("feed-add-menu");
      if (
        addMenu &&
        !addMenu.hidden &&
        !addMenu.contains(event.target) &&
        event.target !== $("feed-add-source")
      ) {
        closeAddMenu();
      }
      const channelMenu = $("feed-channel-menu");
      if (channelMenu && !channelMenu.hidden && !channelMenu.contains(event.target)) {
        closeChannelMenu({ restoreFocus: false });
      }
      const itemMenu = $("feed-item-menu");
      if (itemMenu && !itemMenu.hidden && !itemMenu.contains(event.target)) {
        closeItemMenu({ restoreFocus: false });
      }
      const folderMenu = $("feed-folder-menu");
      if (folderMenu && !folderMenu.hidden && !folderMenu.contains(event.target)) {
        closeFolderMenu({ restoreFocus: false });
      }
    });
    window.addEventListener("resize", () => {
      closeSourceMenu({ restoreFocus: false });
      closeChannelMenu({ restoreFocus: false });
      closeItemMenu({ restoreFocus: false });
      closeFolderMenu({ restoreFocus: false });
      closeAddMenu();
    });
    $("feed-error-retry")?.addEventListener("click", async () => {
      clearError();
      await Promise.all([
        loadMeta(),
        loadSources(),
        loadChannels(),
        loadItems({ reset: true }),
        loadStatus(),
      ]);
    });

    const search = $("feed-search");
    search?.addEventListener("input", () => {
      window.clearTimeout(state.searchTimer);
      state.searchTimer = window.setTimeout(() => {
        state.search = search.value.trim();
        if (state.selected || state.manageOpen) closeReader();
        updateHeader();
        loadItems({ reset: true });
      }, 280);
    });
    search?.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        search.value = "";
        state.search = "";
        if (state.selected || state.manageOpen) closeReader();
        updateHeader();
        loadItems({ reset: true });
      }
    });

    $("feed-list")?.addEventListener("scroll", updateLoadMoreVisibility, {
      passive: true,
    });
    $("feed-load-more")?.addEventListener("click", () => {
      if (state.cursor) {
        loadItems({ append: true });
      } else {
        fetchMoreFromSources();
      }
    });
    $("feed-reader-close")?.addEventListener("click", closeReader);
    $("feed-manage-close")?.addEventListener("click", closeReader);
    $("feed-reader-open-original")?.addEventListener("click", () => {
      const id = state.selected?.id;
      const href = safeLink(state.selected?.url);
      if (!id || !href) return;
      recordInteraction(id, "open_original", "reader");
      openExternalUrl(href);
    });
    $("feed-reader")?.addEventListener("contextmenu", (event) => {
      if (!state.selected) return;
      if (event.target instanceof Element && event.target.closest("a")) return;
      event.preventDefault();
      openItemMenu(state.selected, event.clientX, event.clientY, $("feed-reader"));
    });
    $("feed-item-menu-save")?.addEventListener("click", () => {
      const item = itemById(state.itemMenuId);
      closeItemMenu({ restoreFocus: false });
      if (item) toggleSaved(item.id);
    });
    $("feed-item-menu-hide")?.addEventListener("click", async () => {
      const item = itemById(state.itemMenuId);
      closeItemMenu({ restoreFocus: false });
      if (item) await hideItem(item.id);
    });
    $("feed-item-menu-more")?.addEventListener("click", () => {
      const item = itemById(state.itemMenuId);
      closeItemMenu({ restoreFocus: false });
      if (!item) return;
      recordInteraction(item.id, "more_like", "menu");
      showToast("More like this");
    });
    $("feed-item-menu-less")?.addEventListener("click", () => {
      const item = itemById(state.itemMenuId);
      closeItemMenu({ restoreFocus: false });
      if (!item) return;
      recordInteraction(item.id, "less_like", "menu");
      showToast("Fewer like this");
    });
    $("feed-item-menu-reader")?.addEventListener("click", async () => {
      const item = itemById(state.itemMenuId);
      closeItemMenu({ restoreFocus: false });
      if (!item) return;
      if (state.selected?.id !== item.id) await openItem(item.id, { forceReader: true });
      if (state.selected?.id !== item.id) return;
      if (state.readerMode) renderReader(state.selected);
      else await loadReaderMode();
    });
    $("feed-item-menu-open")?.addEventListener("click", () => {
      const item = itemById(state.itemMenuId);
      const detail = state.selected?.id === item?.id ? state.selected : item;
      const href = safeLink(detail?.url || item?.url);
      closeItemMenu({ restoreFocus: false });
      if (!href) {
        showToast("No external URL for this item", "bad");
        return;
      }
      if (item) recordInteraction(item.id, "open_original", "menu");
      openExternalUrl(href);
    });
    $("feed-item-menu")?.addEventListener("focusout", (event) => {
      const menu = $("feed-item-menu");
      if (menu && !menu.contains(event.relatedTarget)) {
        closeItemMenu({ restoreFocus: false });
      }
    });

    $("feed-menu-toggle")?.addEventListener("click", openRail);
    $("feed-rail-close")?.addEventListener("click", closeRail);

    const splitter = $("feed-splitter");
    splitter?.addEventListener("pointerdown", startSplitterDrag);
    splitter?.addEventListener("keydown", handleSplitterKey);
    const railSplitter = $("feed-rail-splitter");
    railSplitter?.addEventListener("pointerdown", startRailSplitterDrag);
    railSplitter?.addEventListener("keydown", handleRailSplitterKey);
    window.addEventListener("resize", () => {
      applyRailWidth(state.railWidth);
      if (window.innerWidth >= 1000) applyReaderWidth(state.readerWidth);
    });

    document.querySelectorAll("[data-close]").forEach((button) => {
      button.addEventListener("click", () => closeModal(button.dataset.close));
    });
    document.querySelectorAll(".feed-modal-backdrop").forEach((backdrop) => {
      let pressedBackdrop = false;
      backdrop.addEventListener("pointerdown", (event) => {
        pressedBackdrop = event.target === backdrop;
      });
      backdrop.addEventListener("pointercancel", () => {
        pressedBackdrop = false;
      });
      backdrop.addEventListener("click", (event) => {
        const shouldClose = pressedBackdrop && event.target === backdrop;
        pressedBackdrop = false;
        if (shouldClose) closeModal(backdrop.id);
      });
    });

    $("feed-source-kind")?.addEventListener("change", (event) => {
      state.currentKind = event.target.value;
      state.customPipeline = false;
      buildSourceFields(state.currentKind, {});
      setPipelineEditor(null);
      const interval = $("feed-source-interval");
      const kind = kindMeta(state.currentKind);
      if (interval && kind) interval.value = String(Math.max(1, Math.round(kind.default_interval_seconds / 60)));
      const status = $("feed-source-status");
      if (status) {
        status.textContent = "";
        status.dataset.tone = "";
      }
    });
    $("feed-source-pipeline")?.addEventListener("input", () => {
      state.pipelineDirty = true;
      state.customPipeline = true;
      $("feed-source-pipeline-editor")?.setAttribute("open", "");
      const output = pipelineOutput();
      if (output) output.hidden = true;
    });
    $("feed-source-validate")?.addEventListener("click", validatePipelineEditor);
    $("feed-source-trace")?.addEventListener("click", tracePipelineEditor);
    $("feed-source-reload")?.addEventListener("click", async () => {
      try {
        await templatePipeline();
        state.pipelineDirty = false;
        state.customPipeline = false;
        const status = $("feed-source-status");
        if (status) {
          status.textContent = "Pipeline regenerated from template.";
          status.dataset.tone = "good";
        }
      } catch (error) {
        showPipelineOutput(errorMessage(error));
      }
    });
    $("feed-source-form")?.addEventListener("submit", saveSource);
    $("feed-source-test")?.addEventListener("click", testSource);

    $("feed-opml-export")?.addEventListener("click", () => exportSources("opml"));
    $("feed-config-export")?.addEventListener("click", openExportConfig);
    $("feed-config-import")?.addEventListener("click", openImportConfig);
    $("feed-opml-import")?.addEventListener("click", () => $("feed-opml-file")?.click());
    $("feed-opml-file")?.addEventListener("change", async (event) => {
      const file = event.target.files?.[0];
      event.target.value = "";
      await importSources(file);
    });
    $("feed-export-select-all")?.addEventListener("click", () => {
      document
        .querySelectorAll(
          "#feed-export-sources input[type=checkbox], #feed-export-channels input[type=checkbox]"
        )
        .forEach((input) => {
          input.checked = true;
        });
      updateExportConfigCount();
    });
    $("feed-export-clear")?.addEventListener("click", () => {
      document
        .querySelectorAll(
          "#feed-export-sources input[type=checkbox], #feed-export-channels input[type=checkbox]"
        )
        .forEach((input) => {
          input.checked = false;
        });
      updateExportConfigCount();
    });
    $("feed-export-sources")?.addEventListener("change", updateExportConfigCount);
    $("feed-export-channels")?.addEventListener("change", updateExportConfigCount);
    $("feed-export-run")?.addEventListener("click", exportConfig);
    $("feed-export-copy")?.addEventListener("click", async () => {
      const preview = $("feed-export-preview");
      try {
        await navigator.clipboard.writeText(preview?.value || "");
        showToast("Config JSON copied");
      } catch (error) {
        showToast(errorMessage(error), "bad");
      }
    });
    $("feed-config-import-file")?.addEventListener("change", async (event) => {
      const file = event.target.files?.[0];
      event.target.value = "";
      if (!file) return;
      try {
        await loadImportConfig({ content: await file.text() });
      } catch (error) {
        showToast(errorMessage(error), "bad");
      }
    });
    $("feed-config-import-url-load")?.addEventListener("click", () => {
      const url = String($("feed-config-import-url")?.value || "").trim();
      if (!url) {
        setText("feed-config-import-status", "Enter a config URL.");
        return;
      }
      loadImportConfig({ url });
    });
    $("feed-config-import-url")?.addEventListener("keydown", (event) => {
      if (event.key !== "Enter") return;
      event.preventDefault();
      $("feed-config-import-url-load")?.click();
    });
    $("feed-config-import-select-all")?.addEventListener("click", () => {
      document
        .querySelectorAll(
          "#feed-config-import-sources input[type=checkbox], #feed-config-import-channels input[type=checkbox]"
        )
        .forEach((input) => {
          if (!input.disabled) input.checked = true;
        });
      document
        .querySelectorAll("#feed-config-import-channels input:checked")
        .forEach((input) => {
          if (input.dataset.allSources === "false") {
            for (const key of JSON.parse(input.dataset.sourceKeys || "[]")) {
              const source = [
                ...document.querySelectorAll(
                  "#feed-config-import-sources input[type=checkbox]"
                ),
              ].find((entry) => entry.value === key && !entry.disabled);
              if (source) source.checked = true;
            }
          }
        });
      updateImportConfigCount();
    });
    $("feed-config-import-clear")?.addEventListener("click", () => {
      document
        .querySelectorAll(
          "#feed-config-import-sources input[type=checkbox], #feed-config-import-channels input[type=checkbox]"
        )
        .forEach((input) => {
          input.checked = false;
        });
      updateImportConfigCount();
    });
    $("feed-config-import-sources")?.addEventListener("change", updateImportConfigCount);
    $("feed-config-import-channels")?.addEventListener("change", (event) => {
      const input = event.target;
      if (input?.checked && input.dataset?.allSources === "false") {
        for (const key of JSON.parse(input.dataset.sourceKeys || "[]")) {
          const source = [
            ...document.querySelectorAll(
              "#feed-config-import-sources input[type=checkbox]"
            ),
          ].find((entry) => entry.value === key && !entry.disabled);
          if (source) source.checked = true;
        }
      }
      updateImportConfigCount();
    });
    $("feed-config-import-run")?.addEventListener("click", importConfig);
    $("feed-manage-backup")?.addEventListener("click", createBackup);
    $("feed-manage-prune")?.addEventListener("click", pruneNow);

    document.addEventListener("keydown", (event) => {
      const target = event.target;
      const typing =
        target instanceof HTMLElement &&
        (target.matches("input, textarea, select") || target.isContentEditable);
      const modalOpen = [...document.querySelectorAll(".feed-modal-backdrop")].some(
        (modal) => !modal.hidden
      );

      if (event.key === "Escape") {
        const addMenu = $("feed-add-menu");
        if (addMenu && !addMenu.hidden) {
          event.preventDefault();
          closeAddMenu({ restoreFocus: true });
          return;
        }
        const folderMenu = $("feed-folder-menu");
        if (folderMenu && !folderMenu.hidden) {
          event.preventDefault();
          closeFolderMenu();
          return;
        }
        const itemMenu = $("feed-item-menu");
        if (itemMenu && !itemMenu.hidden) {
          event.preventDefault();
          closeItemMenu();
          return;
        }
        const channelMenu = $("feed-channel-menu");
        if (channelMenu && !channelMenu.hidden) {
          event.preventDefault();
          closeChannelMenu();
          return;
        }
        const menu = $("feed-source-menu");
        if (menu && !menu.hidden) {
          event.preventDefault();
          closeSourceMenu();
          return;
        }
        if (modalOpen) {
          document.querySelectorAll(".feed-modal-backdrop").forEach((modal) => {
            if (!modal.hidden) closeModal(modal.id);
          });
          return;
        }
        if (state.selected || state.manageOpen) {
          closeReader();
          return;
        }
        closeRail();
        return;
      }
      if (modalOpen) {
        if (event.key === "Tab") {
          const modal = [...document.querySelectorAll(".feed-modal-backdrop")].find(
            (entry) => !entry.hidden
          );
          const focusable = modal
            ? [...modal.querySelectorAll(
                'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
              )].filter((element) => element.offsetParent !== null)
            : [];
          if (focusable.length) {
            const first = focusable[0];
            const last = focusable[focusable.length - 1];
            if (event.shiftKey && document.activeElement === first) {
              event.preventDefault();
              last.focus();
            } else if (!event.shiftKey && document.activeElement === last) {
              event.preventDefault();
              first.focus();
            }
          }
        }
        return;
      }
      if (typing) return;
      if (event.key === "/") {
        event.preventDefault();
        $("feed-search")?.focus();
        return;
      }
      const interactive =
        target instanceof HTMLElement &&
        Boolean(
          target.closest(
            "button, a, input, select, textarea, [role='button'], [role='menuitem'], [role='separator']"
          )
        );
      if (event.key === "ArrowDown" || event.key === "j") {
        event.preventDefault();
        moveActive(1);
      } else if (event.key === "ArrowUp" || event.key === "k") {
        event.preventDefault();
        moveActive(-1);
      } else if (event.key === " " || event.code === "Space") {
        if (
          interactive &&
          !(target instanceof HTMLElement && target.closest(".feed-item"))
        ) {
          return;
        }
        event.preventDefault();
        toggleReader();
      } else if (event.key === "Enter") {
        if (
          interactive &&
          !(target instanceof HTMLElement && target.closest(".feed-item"))
        ) {
          return;
        }
        event.preventDefault();
        openOriginalItem(selectedOrActive());
      } else if (event.key === "o") {
        const item = selectedOrActive();
        if (item) {
          event.preventDefault();
          openOriginalItem(item);
        }
      } else if (event.key === "s") {
        const item = selectedOrActive();
        if (item) toggleSaved(item.id);
      } else if (event.key === "h") {
        const item = selectedOrActive();
        if (item) hideItem(item.id);
      } else if (event.key === "r") {
        refreshAll();
      }
    });
  };

  const handleOffline = (error) => {
    const message = errorMessage(error);
    setText("feed-view-title", "Feed is not connected");
    setText("feed-view-eyebrow", "Sidecar");
    setText("feed-list-note", "");
    setText("feed-empty-eyebrow", "Sidecar unavailable");
    setText("feed-empty-title", "The Feed backend is not reachable");
    setText(
      "feed-empty-text",
      /permission|backend/i.test(message)
        ? "Approve the backend permission in Settings → Modules → Feed, then retry."
        : message
    );
    const empty = $("feed-empty");
    if (empty) empty.hidden = false;
    const list = $("feed-list");
    if (list) list.hidden = true;
    showError(error);
  };

  window.orqella.ready(async (context) => {
    state.context = context;
    wireEvents();
    try {
      await loadMeta();
      await Promise.all([
        loadMediaPrefix(),
        loadRailWidth(),
        loadReaderWidth(),
        loadShowHiddenSources(),
        loadBlurSensitive(),
        loadSourcesExpanded(),
        loadCollapsedFolders(),
      ]);
      await Promise.all([loadSources(), loadStatus()]);
      await loadChannels();
      await loadRankStatus();
      await loadItems({ reset: true });
      const linked = new URLSearchParams(window.location.search).get("item");
      if (linked) openItem(linked, { forceReader: true });
    } catch (error) {
      handleOffline(error);
    }
  });
})();
