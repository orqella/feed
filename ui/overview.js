(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);

  const setText = (id, value) => {
    const element = $(id);
    if (element) element.textContent = value;
  };

  const setBadge = (text, tone) => {
    const badge = $("feed-ov-badge");
    if (!badge) return;
    badge.textContent = text;
    badge.dataset.tone = tone;
  };

  const openFeed = () => {
    window.orqella.call("module.open", { path: "/" }).catch((error) => {
      console.error(error);
    });
  };

  window.orqella.ready(async () => {
    const open = $("feed-ov-open");
    if (open) open.addEventListener("click", openFeed);

    try {
      const status = await window.orqella.call("backend.request", {
        method: "GET",
        path: "/api/v1/status",
      });
      const storage = status.storage || {};
      const sources = storage.sources ?? 0;
      setBadge(sources > 0 ? "Ready" : "Setup", sources > 0 ? "ok" : "wait");
      setText(
        "feed-ov-line",
        sources > 0
          ? `${sources} source${sources === 1 ? "" : "s"} · ${storage.unread ?? 0} unread`
          : "No sources yet. The reader lands in Phase 1."
      );
      setText(
        "feed-ov-sub",
        sources > 0
          ? "Open the reader to browse and save items."
          : "The Rust sidecar and SQLite store are ready."
      );
      setText("feed-ov-sources", String(sources));
      setText("feed-ov-unread", String(storage.unread ?? 0));
      setText("feed-ov-saved", String(storage.saved ?? 0));
      setText(
        "feed-ov-note",
        storage.fts5 ? "FTS5 ready · local only" : "Local only"
      );
    } catch (error) {
      setBadge("Offline", "offline");
      setText("feed-ov-line", "The Feed sidecar is not running.");
      setText(
        "feed-ov-sub",
        /permission|backend/i.test(String(error?.message || error))
          ? "Grant backend in Settings → Modules → Feed."
          : "Open the module to see the setup status."
      );
      setText("feed-ov-sources", "—");
      setText("feed-ov-unread", "—");
      setText("feed-ov-saved", "—");
      setText("feed-ov-note", "Design + scaffold");
    }
  });
})();
