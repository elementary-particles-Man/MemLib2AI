(function () {
  "use strict";
  const MLA_URL_KEY = "MLA_URL";
  const MLA_TOKEN_KEY = "MLA_TOKEN";

  const $ = (id) => document.getElementById(id);
  if (!$("mla-url")) return; // popup without MLA section

  chrome.storage.local.get([MLA_URL_KEY, MLA_TOKEN_KEY], (data) => {
    if (data[MLA_URL_KEY]) $("mla-url").value = data[MLA_URL_KEY];
    if (data[MLA_TOKEN_KEY]) $("mla-token").value = data[MLA_TOKEN_KEY];
  });

  $("mla-save").addEventListener("click", () => {
    chrome.storage.local.set(
      { [MLA_URL_KEY]: $("mla-url").value, [MLA_TOKEN_KEY]: $("mla-token").value },
      () => {
        $("mla-result").textContent = "保存しました";
      }
    );
  });

  async function call(path, method, body) {
    const base = $("mla-url").value.replace(/\/+$/, "");
    const token = $("mla-token").value;
    $("mla-result").textContent = "...";
    try {
      const opts = { method };
      opts.headers = {
        "Content-Type": "application/json",
        Authorization: `Bearer ${token}`,
      };
      if (body !== undefined) opts.body = JSON.stringify(body);
      const res = await fetch(base + path, opts);
      $("mla-result").textContent = `${res.status}\n${await res.text()}`;
    } catch (e) {
      $("mla-result").textContent = `エラー: ${e}`;
    }
  }

  function parseJsonOrNull(text) {
    const trimmed = text.trim();
    if (!trimmed.startsWith("{")) return null;
    try {
      return JSON.parse(trimmed);
    } catch (_) {
      return null;
    }
  }

  $("mla-health").addEventListener("click", () => call("/health", "GET"));
  $("mla-list").addEventListener("click", () => call("/mla/list_sources", "POST", {}));

  // Accepts JSON {"sha":"...","needle_utf8":"..."} or "<sha> <needle_utf8>"
  $("mla-search").addEventListener("click", () => {
    const raw = $("mla-arg").value;
    const obj = parseJsonOrNull(raw);
    if (obj) {
      return call("/mla/search", "POST", obj);
    }
    const parts = raw.trim().split(/\s+/);
    if (parts.length < 2) {
      $("mla-result").textContent = "入力形式: <sha> <needle_utf8> または JSON";
      return;
    }
    return call("/mla/search", "POST", {
      sha: parts[0],
      needle_utf8: raw.trim().slice(parts[0].length).trim(),
    });
  });

  // Accepts JSON {"sha":"...","start":0,"end":4096,"resolution":"RAW"} or "<sha> [start] [end]"
  $("mla-read").addEventListener("click", () => {
    const raw = $("mla-arg").value;
    const obj = parseJsonOrNull(raw);
    if (obj) {
      return call("/mla/read", "POST", obj);
    }
    const parts = raw.trim().split(/\s+/).filter(Boolean);
    if (parts.length < 1) {
      $("mla-result").textContent = "入力形式: <sha> [start] [end] または JSON";
      return;
    }
    const start = parts.length >= 2 ? Number(parts[1]) : 0;
    const end = parts.length >= 3 ? Number(parts[2]) : start + 4096;
    return call("/mla/read", "POST", {
      sha: parts[0],
      start: Number.isFinite(start) ? start : 0,
      end: Number.isFinite(end) ? end : 4096,
      resolution: "RAW",
    });
  });

  // Uses canonical "path" field (content_utf8 from textarea)
  $("mla-register").addEventListener("click", () => {
    const raw = $("mla-arg").value;
    const obj = parseJsonOrNull(raw);
    if (obj) {
      return call("/mla/register", "POST", obj);
    }
    const firstLine = (raw.split("\n")[0] || "").trim();
    const path = firstLine && !firstLine.includes(" ") ? firstLine : "inline.md";
    return call("/mla/register", "POST", {
      path,
      content_utf8: raw,
    });
  });
})();
