(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  let inFlight = false;

  const call = (method, path) =>
    window.orqella.call("backend.request", { method, path });

  const setText = (id, value) => {
    const element = $(id);
    if (element) element.textContent = value;
  };

  const setTone = (element, tone) => {
    if (element) element.dataset.tone = tone;
  };

  const setBadge = (text, tone) => {
    const badge = $("feed-badge");
    if (!badge) return;
    badge.textContent = text;
    setTone(badge, tone);
    setTone($("feed-sidecar-dot"), tone);
  };

  const bytes = (value) => {
    const number = Number(value);
    if (!Number.isFinite(number) || number <= 0) return "0 B";
    const units = ["B", "KB", "MB", "GB", "TB"];
    let size = number;
    let index = 0;
    while (size >= 1024 && index < units.length - 1) {
      size /= 1024;
      index += 1;
    }
    return `${size >= 10 || index === 0 ? Math.round(size) : size.toFixed(1)} ${units[index]}`;
  };

  const uptime = (seconds) => {
    const total = Math.max(0, Math.floor(Number(seconds) || 0));
    if (total < 60) return `${total}s`;
    const minutes = Math.floor(total / 60);
    if (minutes < 60) return `${minutes}m`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `${hours}h ${minutes % 60}m`;
    return `${Math.floor(hours / 24)}d ${hours % 24}h`;
  };

  const shortPath = (value) => {
    const text = String(value || "");
    if (text.length <= 52) return text;
    return `…${text.slice(-51)}`;
  };

  const sourceChip = (kind) => {
    const chip = document.createElement("span");
    chip.className = "feed-source-chip";
    chip.dataset.kind = kind.kind;
    chip.dataset.planned = String(!kind.available);

    const dot = document.createElement("span");
    dot.className = "feed-source-dot";
    dot.setAttribute("aria-hidden", "true");

    const label = document.createElement("span");
    label.textContent = kind.label;

    chip.append(dot, label);
    return chip;
  };

  const render = (status, meta) => {
    const storage = status.storage || {};
    const scheduler = status.scheduler || {};
    const features = meta.features || {};
    const ingestion = Boolean(features.ingestion);

    setBadge("Sidecar online", "ok");
    setText("feed-phase", ingestion ? "Phase 1 · reader" : "Phase 0 · scaffold");
    setText(
      "feed-hero-title",
      ingestion
        ? "Sources are ready. Open a channel and read."
        : "The plumbing is ready. Ingestion is next."
    );
    setText(
      "feed-hero-text",
      ingestion
        ? "Add a source, choose a channel, and Feed will keep the store fresh in the background."
        : "The Rust sidecar is running, the SQLite store is open, and the module bridge is authenticated. The reader and source adapters land in Phase 1."
    );

    setText("feed-count-sources", String(storage.sources ?? 0));
    setText("feed-count-items", String(storage.items ?? 0));
    setText("feed-count-unread", String(storage.unread ?? 0));

    setText("feed-version", `feed-server v${status.version || meta.version || "0.1.0"}`);
    setText("feed-uptime", `Up ${uptime(status.uptime_seconds)} · started ${String(status.started_at || "").replace("T", " ").replace("Z", " UTC")}`);
    setText("feed-size", bytes((storage.db_bytes || 0) + (storage.wal_bytes || 0)));
    setText("feed-db", shortPath(status.db_path || "data/feed.db"));
    const db = $("feed-db");
    if (db) db.title = status.db_path || "";

    setText("feed-fts", storage.fts5 ? "FTS5 on" : "FTS5 off");
    setText("feed-scheduler", scheduler.running ? "running" : "not running");
    setText("feed-due", `${scheduler.due_sources ?? 0} due`);
    setText("feed-node", status.node || "hub");
    setText("feed-source-count", `${(meta.source_kinds || []).length} adapters`);

    const grid = $("feed-source-grid");
    if (grid) {
      grid.replaceChildren(...(meta.source_kinds || []).map(sourceChip));
    }

    const offline = $("feed-offline");
    if (offline) offline.hidden = true;
    const detail = $("feed-error-detail");
    if (detail) detail.textContent = "";
  };

  const renderOffline = (error) => {
    const message = String(error?.message || error || "The sidecar did not respond.");
    const permission = /permission|backend|not granted/i.test(message);

    setBadge("Sidecar offline", "offline");
    setText("feed-phase", "Phase 0 · scaffold");
    setText("feed-hero-title", "The page is installed; the sidecar is not reachable.");
    setText(
      "feed-hero-text",
      "The module manifest and UI are valid. Start the Rust sidecar and approve the backend permission to see live storage status."
    );
    setText("feed-count-sources", "—");
    setText("feed-count-items", "—");
    setText("feed-count-unread", "—");
    setText("feed-version", "—");
    setText("feed-uptime", "Waiting for the sidecar…");
    setText("feed-size", "—");
    setText("feed-db", "—");
    setText("feed-fts", "—");
    setText("feed-scheduler", "—");
    setText("feed-due", "—");
    setText("feed-source-count", "—");

    const grid = $("feed-source-grid");
    if (grid) {
      const chip = document.createElement("span");
      chip.className = "feed-source-chip";
      chip.textContent = "Catalog unavailable while the sidecar is offline";
      grid.replaceChildren(chip);
    }

    const offline = $("feed-offline");
    if (offline) offline.hidden = false;

    const detail = $("feed-error-detail");
    if (detail) {
      detail.textContent = permission
        ? "Permission denied · Settings → Modules → Feed → grant backend"
        : message;
    }
  };

  const setBusy = (busy) => {
    const refresh = $("feed-refresh");
    if (refresh) {
      refresh.disabled = busy;
      refresh.textContent = busy ? "Refreshing…" : "Refresh status";
    }
    const retry = $("feed-retry");
    if (retry) retry.disabled = busy;
  };

  const load = async () => {
    if (inFlight) return;
    inFlight = true;
    setBusy(true);
    setBadge("Connecting…", "wait");
    try {
      const [status, meta] = await Promise.all([
        call("GET", "/api/v1/status"),
        call("GET", "/api/v1/meta"),
      ]);
      render(status, meta);
    } catch (error) {
      renderOffline(error);
    } finally {
      inFlight = false;
      setBusy(false);
    }
  };

  window.orqella.ready(() => {
    const refresh = $("feed-refresh");
    if (refresh) refresh.addEventListener("click", load);
    const retry = $("feed-retry");
    if (retry) retry.addEventListener("click", load);
    load();
  });
})();
