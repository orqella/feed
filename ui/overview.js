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

  const fmtRelative = (value) => {
    if (!value) return "";
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return "";
    const minutes = Math.floor(Math.max(0, Date.now() - date.getTime()) / 60000);
    if (minutes < 60) return `${minutes}m`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `${hours}h`;
    return `${Math.floor(hours / 24)}d`;
  };

  const open = (itemId) => {
    const path = itemId ? `/?item=${encodeURIComponent(itemId)}` : "/";
    window.orqella.call("module.open", { path }).catch((error) => {
      console.error(error);
    });
  };

  const renderItems = (items) => {
    const list = $("feed-ov-list");
    if (!list) return;
    if (!items.length) {
      const empty = document.createElement("p");
      empty.className = "small muted feed-ov-empty";
      empty.textContent = "No items yet. Add a source or refresh.";
      list.replaceChildren(empty);
      return;
    }
    list.replaceChildren(
      ...items.map((item) => {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "feed-ov-item";
        button.addEventListener("click", () => open(item.id));

        const meta = document.createElement("span");
        meta.className = "feed-ov-meta";
        meta.dataset.kind = item.source_kind;
        const dot = document.createElement("span");
        dot.className = "feed-source-dot";
        dot.setAttribute("aria-hidden", "true");
        const source = document.createElement("span");
        source.textContent = item.source_name;
        const time = document.createElement("span");
        time.textContent = fmtRelative(item.published_at || item.fetched_at);
        meta.append(dot, source, time);

        const title = document.createElement("span");
        title.className = "feed-ov-item-title";
        title.textContent = item.title;

        button.append(meta, title);
        return button;
      })
    );
  };

  window.orqella.ready(async () => {
    const openButton = $("feed-ov-open");
    if (openButton) openButton.addEventListener("click", () => open());

    try {
      const showHidden =
        (await window.orqella
          .call("storage.get", { key: "feed.show_hidden_sources" })
          .catch(() => false)) === true;
      const visibility = showHidden ? "&include_hidden_sources=true" : "";
      const statusRequest = window.orqella.call("backend.request", {
        method: "GET",
        path: `/api/v1/status${showHidden ? "?include_hidden_sources=true" : ""}`,
      }).catch(() => null);
      const payload = await window.orqella.call("backend.request", {
        method: "GET",
        path: `/api/v1/items?channel=for-you&state=all&sort=new&limit=3&include_counts=false${visibility}`,
      });
      renderItems(Array.isArray(payload?.items) ? payload.items : []);
      const status = await statusRequest;
      if (!status) {
        setBadge("Ready", "ok");
        setText("feed-ov-note", "Counts unavailable");
        return;
      }
      const storage = status.storage || {};
      const sources = storage.sources ?? 0;
      const empty = document.querySelector(".feed-ov-empty");
      if (empty) empty.textContent = sources ? "No new items. Open Feed to check source status." : "No sources. Open Feed to paste a feed URL.";
      setBadge(sources > 0 ? "Ready" : "Setup", sources > 0 ? "ok" : "wait");
      setText("feed-ov-sources", String(sources));
      setText("feed-ov-items", String(storage.items ?? 0));
      setText("feed-ov-saved", String(storage.saved ?? 0));
      setText("feed-ov-note", storage.fts5 ? "FTS5 · local only" : "Local only");
    } catch (error) {
      setBadge("Offline", "offline");
      setText("feed-ov-sources", "—");
      setText("feed-ov-items", "—");
      setText("feed-ov-saved", "—");
      setText("feed-ov-note", /permission|backend/i.test(String(error?.message || error)) ? "Grant backend permission" : "Sidecar not running");
      const list = $("feed-ov-list");
      if (list) {
        const empty = document.createElement("p");
        empty.className = "small muted feed-ov-empty";
        empty.textContent = "Open Feed to finish setup.";
        list.replaceChildren(empty);
      }
    }
  });
})();
