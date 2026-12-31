// The TripleTrail server UI: dataset management over the admin API (/$/...) and MatGUI for queries.
// Plain JavaScript, no build step. Everything the page shows comes from the server's own JSON.
"use strict";

(function () {
  const MATGUI = document.currentScript.dataset.matgui;
  const UI = "/$/ui/";
  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));

  // What every page shares (#41): storage, formatting, elements, toasts, copy buttons and the
  // API client, from core/kit.js.
  const Kit = window.TripleTrailKit;
  const { store, fmtNum, fmtBytes, fmtTime, fmtAgo, fmtDuration, el, toast, copyText, copyButton, withCopy, ApiError } = Kit;
  const TOKEN_KEY = "tripletrail-admin-token";
  // "View as" (#205): an admin runs the query page as another caller, for this tab only.
  const VIEW_AS_KEY = "tripletrail-view-as";
  let viewed = null; // see asViewed
  const viewAs = {
    get() { try { return JSON.parse(sessionStorage.getItem(VIEW_AS_KEY)); } catch (e) { return null; } },
    set(v) {
      try { v ? sessionStorage.setItem(VIEW_AS_KEY, JSON.stringify(v)) : sessionStorage.removeItem(VIEW_AS_KEY); } catch (e) { /* ignore */ }
      viewAsBanner();
      viewed = null;
    },
    /** The request headers of the view: the admin's token plus whom to run as. */
    headers() {
      const v = viewAs.get();
      const h = {};
      const token = store.get(TOKEN_KEY);
      if (token) h.Authorization = "Bearer " + token;
      if (!v) return h;
      h["X-TripleTrail-View-As"] = v.agent || "anonymous";
      if (v.groups && v.groups.length) h["X-TripleTrail-View-As-Groups"] = v.groups.join(",");
      return h;
    },
  };
  function viewAsBanner() {
    const banner = document.getElementById("view-as-banner");
    if (!banner) return;
    const v = viewAs.get();
    banner.hidden = !v;
    if (!v) { banner.replaceChildren(); return; }
    const who = v.agent ? v.agent + (v.groups && v.groups.length ? " (groups " + v.groups.join(", ") + ")" : " (no groups)") : "an anonymous caller";
    banner.replaceChildren(
      document.createTextNode("Queries on this page run as " + who + ": you see what they see. "),
      Object.assign(document.createElement("button"), { type: "button", className: "btn small", textContent: "Stop viewing as", onclick: () => { viewAs.set(null); if (page === "records" || page === "search") route(); } }));
  }
  const THEME_KEY = "tripletrail-theme";

  /** Figure tiles: `[label, value, extra, hint]`, the hint a one-line explanation under it. */
  function stats(target, items) {
    target.replaceChildren(...items.map(([label, value, extra, hint]) =>
      el("div", {}, el("dt", {}, label), el("dd", {}, el("strong", {}, value), extra ? el("span", { class: "muted small" }, extra) : null),
        hint ? el("dd", { class: "stat-hint muted small" }, hint) : null)));
  }
  function kv(target, items) {
    target.replaceChildren(...items.filter(([, v]) => v != null && v !== "").flatMap(([k, v]) => [el("dt", {}, k), el("dd", {}, v)]));
  }
  // ---------- API ----------
  /** Whether the server knows its callers by key (--auth-config), and what a change needs. */
  const KEYS = document.documentElement.dataset.auth === "keys";
  const credential = KEYS ? "an API key" : "the admin token";
  // The kit's client with the admin token; a 401 asks for the token.
  const authorization = () => { const token = store.get(TOKEN_KEY); return token ? { Authorization: "Bearer " + token } : {}; };
  const ask = Kit.client({ headers: authorization, unauthorized: () => openToken(`That needs ${credential}.`) });
  // Every page starts from the list of datasets. A server closed to callers without a key
  // (`anonymous: false`) refuses it, and the page is drawn again once there is one (#2062).
  let closed = false;
  const api = async (method, path, options) => {
    const list = method === "GET" && path === "/$/datasets";
    try {
      const answer = await ask(method, path, options);
      if (list) closed = false;
      return answer;
    } catch (e) {
      if (list) closed = e.status === 401;
      throw e;
    }
  };
  // For what a page only shows: a refusal opens no dialog, as the caller asked for no change (#1806).
  const look = Kit.client({ headers: authorization });
  /** What a page can do without: null when the caller may not read it. */
  const ifAllowed = (path) => look("GET", path).catch((e) => { if (e.status === 401 || e.status === 403) return null; throw e; });
  const fail = (e) => toast(e.message || String(e), "bad");

  // ---------- theme: auto, light or dark, shared with MatGUI's data-theme ----------
  const media = matchMedia("(prefers-color-scheme: dark)");
  // The first visit's theme (--ui-theme); the viewer's own choice is kept over it.
  const THEME_DEFAULT = document.documentElement.dataset.uiTheme || "auto";
  function applyTheme() {
    const yasgui = window.TripleTrailQuery && window.TripleTrailQuery.matgui();
    const pref = store.get(THEME_KEY) || THEME_DEFAULT;
    const theme = pref === "auto" ? (media.matches ? "dark" : "light") : pref;
    document.documentElement.setAttribute("data-theme", theme);
    if (yasgui && yasgui.themeManager && yasgui.themeManager.getTheme() !== theme) {
      if (pref === "auto") yasgui.themeManager.followSystem(); else yasgui.themeManager.setTheme(theme);
    }
    const b = $("#theme-btn");
    b.title = "Theme: " + pref;
    b.setAttribute("aria-label", "Theme: " + pref + " (click to change)");
  }
  $("#theme-btn").addEventListener("click", () => {
    const order = ["auto", "light", "dark"];
    const next = order[(order.indexOf(store.get(THEME_KEY) || THEME_DEFAULT) + 1) % 3];
    store.set(THEME_KEY, next === THEME_DEFAULT ? null : next);
    applyTheme();
    toast("Theme: " + next);
  });
  media.addEventListener("change", applyTheme);
  // MatGUI's own theme switch writes data-theme: remember that choice too.
  new MutationObserver(() => {
    const t = document.documentElement.getAttribute("data-theme");
    const pref = store.get(THEME_KEY) || THEME_DEFAULT;
    const expected = pref === "auto" ? (media.matches ? "dark" : "light") : pref;
    if (t && t !== expected) store.set(THEME_KEY, t);
  }).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });

  // ---------- dialogs ----------
  for (const d of $$("dialog")) {
    d.addEventListener("click", (e) => {
      if (e.target === d || e.target.closest("[data-close]")) d.close();
    });
  }
  // The question asked last, until it is answered: answers it with what the dialog closed with.
  let answer = null;
  function confirmDialog(title, text, extra) {
    const d = $("#confirm-dialog");
    // The browser sends "close" a moment after the dialog closed. A question asked before that
    // answers the one before it first, which then can't take its answer (#1963).
    if (answer) answer();
    $("#confirm-title").textContent = title;
    $("#confirm-text").textContent = text;
    $("#confirm-extra").hidden = !extra;
    $("#confirm-check").checked = false;
    if (extra) $("#confirm-extra span").textContent = extra;
    d.returnValue = "";
    d.showModal();
    return new Promise((resolve) => {
      const closed = () => { if (!d.open) own(); };
      const own = () => {
        d.removeEventListener("close", closed);
        answer = null;
        resolve(d.returnValue === "ok" ? { ok: true, checked: $("#confirm-check").checked } : { ok: false });
      };
      answer = own;
      d.addEventListener("close", closed);
    });
  }

  // ---------- admin token ----------
  let serverInfo = null;
  function openToken(why) {
    const d = $("#token-dialog");
    if (d.open) return;
    $("#token-why").textContent = (why ? why + " " : "") + (KEYS ? "What you may read and change depends on your API key." : "Changes to datasets need the server's admin token.") + " It is kept in this browser only.";
    $("#token-title").textContent = KEYS ? "API key" : "Admin token";
    $("#token-label").textContent = KEYS ? "API key" : "Token";
    $("#token-form").token.value = store.get(TOKEN_KEY) || "";
    d.showModal();
  }
  function tokenState() {
    const has = !!store.get(TOKEN_KEY);
    const signedIn = sso && sso.signedIn;
    const b = $("#token-btn");
    b.classList.toggle("on", has || !!signedIn);
    b.title = signedIn ? "Signed in as " + signedIn.agent : serverInfo && serverInfo.changes === "open" ? "No admin token is configured on this server" : has ? (KEYS ? "API key saved" : "Admin token saved") : KEYS ? "API key" : "Admin token";
    b.setAttribute("aria-label", b.title);
  }
  $("#token-btn").addEventListener("click", () => openToken());
  $("#token-form").addEventListener("submit", () => {
    store.set(TOKEN_KEY, $("#token-form").token.value.trim() || null);
    tokenState();
    loadDefaults();
    showAgain();
  });
  $("#token-clear").addEventListener("click", () => { store.set(TOKEN_KEY, null); tokenState(); $("#token-dialog").close(); loadDefaults(); showAgain(); });
  /** The pages that show what the caller may read, read again as another caller. */
  function showAgain() {
    document.dispatchEvent(new Event("tripletrail-key"));
    if (closed) route();
    else if (page === "datasets") renderDatasets();
    else if (page === "tasks") renderTasks();
    else if (page === "server") renderServer();
  }
  // The default dataset and the per-dataset map views (--default-dataset, --map-view): with
  // authentication, the server names only datasets the caller may list. A page load carries no
  // token, so they are asked for again with it, and again once it changes.
  async function loadDefaults() {
    try {
      const h = {};
      const token = store.get(TOKEN_KEY);
      if (token) h.Authorization = "Bearer " + token;
      const r = await fetch("/$/ui/config.json", { headers: h });
      if (!r.ok) return;
      const config = await r.json();
      licenceBanner(config.license);
      const d = (config.site || {}).defaults || {};
      const root = document.documentElement;
      root.dataset.defaultDataset = d.dataset || "";
      root.dataset.mapViews = JSON.stringify(d.mapViews || {});
    } catch (e) { /* the page's own attributes stay */ }
  }

  // ---------- single sign-on (#198, TripleTrail Enterprise) ----------
  // A browser signs in with the organisation's identity provider; the session is an
  // HttpOnly cookie the page never sees. Without browser sign-in /$/sso lists no choices.
  let sso = null;
  let ssoLoaded = null;
  /** Who is signed in with single sign-on, once that is known; "" for nobody. */
  const who = async () => { await ssoLoaded; return (sso && sso.signedIn && sso.signedIn.agent) || ""; };
  async function loadSso() {
    try {
      const r = await fetch("/$/sso", { headers: { Accept: "application/json" } });
      sso = r.ok ? await r.json() : null;
    } catch (e) { sso = null; }
    if (sso && !sso.signedIn && !(sso.signIn || []).length) sso = null;
    const box = $("#sso-box");
    box.hidden = !sso;
    if (!sso) return;
    const here = (window.ttPath?.() ?? location.pathname) + location.search + location.hash;
    const who = $("#sso-who"), buttons = $("#sso-buttons");
    if (sso.signedIn) {
      const g = sso.signedIn.groups || [];
      who.textContent = "Signed in as " + sso.signedIn.agent + (g.length ? " (groups " + g.join(", ") + ")" : "") + ".";
      buttons.replaceChildren(el("button", { class: "btn", type: "button", onclick: async () => {
        // With an address to sign out at the provider too (enterprise#202), there and back here.
        const at = await fetch("/$/sso/logout?return=" + encodeURIComponent(here), { method: "POST" })
          .then((r) => (r.status === 200 ? r.json() : null)).catch(() => null);
        if (at && at.signOutAtProvider) location.assign(at.signOutAtProvider); else location.reload();
      } }, "Sign out"));
    } else {
      who.textContent = "Sign in with your organisation's account:";
      buttons.replaceChildren(...sso.signIn.map((c) => el("a", { class: "btn primary", href: c.login + "&return=" + encodeURIComponent(here) }, c.name)));
    }
    tokenState();
  }

  // ---------- readiness ----------
  async function pollReady() {
    let state = "bad", text = "unreachable";
    try {
      // `report`: 200 whether ready or not, so a server still starting is no failed request
      // in the console (#420).
      const r = await fetch("/$/ready?report");
      const j = await r.json().catch(() => ({}));
      if (r.ok && j.ready) { state = "ok"; text = "ready"; }
      else if (j.stopping) { state = "bad"; text = "stopping"; }
      else if (j.starting) { state = "warn"; text = "starting"; }
      else { state = "warn"; text = "building indexes"; }
    } catch (e) { /* unreachable */ }
    $("#status-dot").className = "dot " + state;
    $("#status-text").textContent = text;
  }
  $("#status-btn").addEventListener("click", () => go("server"));

  // ---------- datasets ----------
  let datasets = [];
  let allStats = {};
  let statsShown = false; // whether the caller may read /$/stats
  const byName = (n) => datasets.find((d) => d.name === n);
  const realDatasets = () => datasets.filter((d) => !d.alias);

  async function loadDatasets() {
    const [list, s, info] = await Promise.all([api("GET", "/$/datasets"), ifAllowed("/$/stats"), ifAllowed("/$/server")]);
    datasets = list.datasets;
    allStats = (s && s.datasets) || {};
    statsShown = !!s;
    serverInfo = info;
    tokenState();
  }

  function modeChip(d) {
    if (d.alias) return el("span", { class: "chip alias" }, "alias");
    return el("span", { class: "chip " + (d.mode === "read-only" ? "ro" : "") }, d.mode);
  }
  function readyDot(d) {
    if (d.alias) return el("span", { class: "dot " + (d["ds.state"] ? "ok" : "bad"), title: d["ds.state"] ? "target attached" : "target missing" });
    return el("span", { class: "dot " + (d.spatialIndexReady ? "ok" : "warn"), title: d.spatialIndexReady ? "spatial index ready" : "building the spatial index" });
  }

  async function renderDatasets() {
    try { await loadDatasets(); } catch (e) { fail(e); return; }
    const real = realDatasets();
    const total = (k) => real.reduce((a, d) => a + ((allStats["/" + d.name] || {})[k] || 0), 0);
    stats($("#overview"), [
      ["Datasets", fmtNum(real.length), datasets.length > real.length ? `+ ${datasets.length - real.length} aliases` : null],
      ...(statsShown ? [
        ["Triples", fmtNum(total("triples"))],
        ["On disk", fmtBytes(total("sizeOnDisk"))],
        ["Memory-mapped", fmtBytes(total("mappedBytes"))],
        ["Requests", fmtNum(total("Requests")), total("RequestsBad") ? `${fmtNum(total("RequestsBad"))} failed` : null],
      ] : []),
      ...(serverInfo ? [["Uptime", fmtDuration(serverInfo.uptime)]] : []),
    ]);
    datasetsTools();
    drawDatasets();
  }

  // ---------- the datasets table (#1210): search, mode, sort and columns ----------
  const DT = window.TripleTrailDatasetsTable;
  const DS_COLS_KEY = "tripletrail-datasets-columns";
  // Search, mode and sort are in the page's link (?q=, ?mode=, ?sort=, ?dir=), the columns in the browser.
  const dsView = { q: "", mode: "all", sort: "name", dir: 1, cols: DT.shownColumns(store.get(DS_COLS_KEY)) };
  function dsFromLink() {
    const p = new URLSearchParams(location.search);
    dsView.q = p.get("q") || "";
    dsView.mode = ["read-write", "read-only", "alias"].includes(p.get("mode")) ? p.get("mode") : "all";
    dsView.sort = p.get("sort") === "name" || DT.COLUMNS.some((c) => c.key === p.get("sort")) ? p.get("sort") : "name";
    dsView.dir = p.get("dir") === "desc" ? -1 : 1;
  }
  function dsToLink() {
    if (page !== "datasets" || /\/datasets\/./.test((window.ttPath?.() ?? location.pathname))) return;
    const p = new URLSearchParams();
    if (dsView.q) p.set("q", dsView.q);
    if (dsView.mode !== "all") p.set("mode", dsView.mode);
    if (dsView.sort !== "name") p.set("sort", dsView.sort);
    if (dsView.dir < 0) p.set("dir", "desc");
    const qs = p.toString();
    history.replaceState(null, "", (window.ttPath?.() ?? location.pathname) + (qs ? "?" + qs : "") + location.hash);
  }
  /** The search box, the mode filter, the count and the Columns menu: made once, kept while typing. */
  function datasetsTools() {
    const box = $("#datasets-tools");
    if (box.dataset.made) {
      box.querySelector("#datasets-search").value = dsView.q;
      for (const b of box.querySelectorAll("[data-mode]")) b.setAttribute("aria-pressed", String(b.dataset.mode === dsView.mode));
      return;
    }
    box.dataset.made = "1";
    const search = el("input", { type: "search", id: "datasets-search", class: "ds-search", placeholder: "Search by name, title or description", "aria-label": "Search datasets", value: dsView.q,
      oninput: (e) => { dsView.q = e.target.value; drawDatasets(); } });
    const modes = el("div", { class: "ds-modes", role: "group", "aria-label": "Mode" },
      [["all", "All"], ["read-write", "Read-write"], ["read-only", "Read-only"], ["alias", "Aliases"]].map(([k, label]) =>
        el("button", { type: "button", class: "btn", "data-mode": k, "aria-pressed": String(dsView.mode === k),
          onclick: () => { dsView.mode = k; for (const b of modes.querySelectorAll("[data-mode]")) b.setAttribute("aria-pressed", String(b.dataset.mode === k)); drawDatasets(); } }, label)));
    const menu = el("div", { class: "ds-cols-menu", id: "datasets-columns", hidden: true });
    const drawMenu = () => menu.replaceChildren(
      el("div", { class: "ds-cols-head" }, el("span", { class: "muted small" }, "Show columns"),
        el("button", { type: "button", class: "btn small", onclick: () => { dsView.cols = DT.defaults(); store.set(DS_COLS_KEY, null); drawMenu(); drawDatasets(); } }, "Reset")),
      el("div", { class: "ds-cols-list" }, DT.COLUMNS.map((c) => el("label", {},
        el("input", { type: "checkbox", checked: dsView.cols.includes(c.key), onchange: (e) => {
          dsView.cols = DT.COLUMNS.map((x) => x.key).filter((k) => (k === c.key ? e.target.checked : dsView.cols.includes(k)));
          store.set(DS_COLS_KEY, JSON.stringify(dsView.cols));
          drawDatasets();
        } }), " ", c.label))),
      el("p", { class: "muted small" }, "Name and the Query and Map buttons are always shown. The choice is kept in this browser."));
    drawMenu();
    const toggle = el("button", { type: "button", class: "btn", id: "datasets-columns-btn", "aria-expanded": "false", "aria-controls": "datasets-columns",
      onclick: () => { menu.hidden = !menu.hidden; toggle.setAttribute("aria-expanded", String(!menu.hidden)); } }, "Columns");
    const wrap = el("div", { class: "ds-cols" }, toggle, menu);
    document.addEventListener("click", (e) => { if (!menu.hidden && !wrap.contains(e.target)) { menu.hidden = true; toggle.setAttribute("aria-expanded", "false"); } });
    wrap.addEventListener("keydown", (e) => { if (e.key === "Escape" && !menu.hidden) { menu.hidden = true; toggle.setAttribute("aria-expanded", "false"); toggle.focus(); } });
    box.replaceChildren(search, modes, el("span", { class: "grow" }), el("span", { class: "muted small", id: "datasets-count", "aria-live": "polite" }), wrap);
  }
  /** One cell of a column. */
  function dsCell(c, r) {
    const { d, s } = r;
    const v = c.value(r);
    const blank = () => el("td", { class: c.num ? "num" : "" }, el("span", { class: "muted" }, "–"));
    switch (c.key) {
      case "title": return el("td", { class: "ds-wide ds-title" }, v ? el("div", { class: "clamp", title: v }, v) : "");
      case "description": return el("td", { class: "ds-wide ds-desc muted" }, v ? el("div", { class: "clamp", title: v, tabindex: "0", role: "note", "aria-label": "Description: " + v }, v) : "");
      case "mode": return el("td", {}, modeChip(d));
      case "triples": case "graphs": case "queries": case "updates": case "failed": return v == null ? blank() : el("td", { class: "num" }, fmtNum(v));
      case "requests": return v == null ? blank() : el("td", { class: "num" }, fmtNum(v), s.RequestsBad ? el("div", { class: "small bad-text" }, fmtNum(s.RequestsBad) + " failed") : null);
      case "sizeOnDisk": case "mappedBytes": return v == null ? blank() : el("td", { class: "num" }, fmtBytes(v));
      case "lastWrite": case "attached": return v == null ? blank() : el("td", { class: "num muted", title: fmtTime(c.key === "lastWrite" ? s.lastWrite : s.attached || d.attached) }, fmtAgo(v));
      case "location": return el("td", { class: "path", title: v || "" }, v || el("span", { class: "muted" }, "in memory"));
      default: return v == null ? blank() : el("td", {}, v);
    }
  }
  function drawDatasets() {
    const rows = datasets.map((d) => ({ d, s: allStats["/" + (d.alias ? d.target : d.name)] || {} }));
    const shown = DT.sort(DT.filter(rows, dsView.q, dsView.mode), dsView.sort, dsView.dir);
    const cols = DT.COLUMNS.filter((c) => dsView.cols.includes(c.key));
    const head = (key, label, cls) => {
      const on = dsView.sort === key;
      return el("th", { scope: "col", class: cls || null, "aria-sort": on ? (dsView.dir > 0 ? "ascending" : "descending") : "none" },
        el("button", { type: "button", class: "th-sort" + (on ? " on" : ""), "data-sort": key,
          title: on ? `Sorted by ${label.toLowerCase()}, ${dsView.dir > 0 ? "ascending" : "descending"}: click to reverse` : `Sort by ${label.toLowerCase()}`,
          onclick: () => { dsView.dir = on ? -dsView.dir : 1; dsView.sort = key; drawDatasets(); $(`#datasets-table [data-sort="${key}"]`)?.focus(); } },
        label, el("span", { class: "th-arrow", "aria-hidden": "true" }, on ? (dsView.dir > 0 ? "▲" : "▼") : "↕")));
    };
    $("#datasets-table").classList.toggle("ds-many", cols.length > 8);
    $("#datasets-table thead").replaceChildren(el("tr", {},
      el("th", { scope: "col", class: "ds-open" }, el("span", { class: "visually-hidden" }, "Open in")),
      head("name", "Name", "ds-name"),
      cols.map((c) => head(c.key, c.label, (c.num ? "num" : "") + (c.wide ? " ds-wide" : "")))));
    $("#datasets-table tbody").replaceChildren(...shown.map((r) => {
      const d = r.d;
      const open = () => go("datasets/" + encodeURIComponent(d.name));
      return el("tr", { class: "clickable", onclick: (e) => { if (!e.target.closest("button, a, input")) open(); } },
        el("td", { class: "ds-open" },
          el("button", { class: "btn small", type: "button", title: "Query " + d.name, onclick: () => go("query/" + encodeURIComponent(d.name)) }, "Query"),
          el("button", { class: "btn small", type: "button", title: "Open " + d.name + " on the map", onclick: () => go("map/" + encodeURIComponent(d.name)) }, "Map")),
        el("td", { class: "ds-name" }, el("span", { class: "name" }, readyDot(d),
          el("button", { type: "button", class: "link-btn", title: "Details of " + d.name, onclick: open }, d.name),
          ...(d.aliases || []).map((a) => el("span", { class: "chip alias", title: "alias" }, a)))),
        cols.map((c) => dsCell(c, r)));
    }));
    $("#datasets-count").textContent = datasets.length ? `${shown.length} of ${datasets.length}` : "";
    $("#datasets-empty").hidden = datasets.length > 0;
    const none = $("#datasets-nomatch");
    none.hidden = !datasets.length || shown.length > 0;
    if (!none.hidden) none.replaceChildren("No dataset matches the search. ",
      el("button", { type: "button", class: "btn small", onclick: () => { dsView.q = ""; dsView.mode = "all"; datasetsTools(); drawDatasets(); $("#datasets-search").focus(); } }, "Clear the search"));
    dsToLink();
  }
  $("#refresh-btn").addEventListener("click", renderDatasets);

  // ---------- one dataset (#1211): a header, an "Open in" row, and sections by task ----------
  let current = null;
  /** The dialog's sections: a dataset's, and an alias's. */
  const DS_SECTIONS = [["overview", "Overview"], ["connect", "Connect"], ["add", "Add data"], ["checks", "Write checks"], ["limits", "Limits"], ["maint", "Maintenance"]];
  const ALIAS_SECTIONS = [["overview", "Overview"], ["connect", "Connect"], ["swap", "Swap target"], ["maint", "Remove alias"]];
  let dsSection = "overview";
  /** Shows one section of the dialog, and keeps it in the page's link (`?section=`). */
  function showSection(ds, sec) {
    const list = ds.alias ? ALIAS_SECTIONS : DS_SECTIONS;
    if (!list.some(([k]) => k === sec)) sec = "overview";
    dsSection = sec;
    for (const b of $$("#ds-nav button")) {
      if (b.dataset.section === sec) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
    }
    const writable = !ds.alias && ds.mode === "read-write";
    for (const box of $$("#ds-dialog .ds-sec")) {
      let on = box.dataset.section === sec;
      if (box.id === "ds-upload") on = on && writable;
      if (box.id === "ds-readonly") on = on && !writable;
      box.hidden = !on;
    }
    const path = window.ttPath?.() ?? location.pathname;
    if (/\/datasets\/./.test(path)) history.replaceState(null, "", path + (sec === "overview" ? "" : "?section=" + sec) + location.hash);
  }
  /** The endpoints of a dataset, each with the clients that use it. */
  function endpoints(ds) {
    const base = location.origin + "/" + encodeURIComponent(ds.name);
    const writes = ds.mode === "read-write";
    return [
      ["SPARQL query", base + "/sparql", "Any SPARQL 1.1 client: MatGUI, rdflib, Jena, YASGUI."],
      ["SPARQL update", base + "/update", writes ? "SPARQL 1.1 Update; needs a write token when the server asks for one." : "Read-only: updates are refused."],
      ["Graph Store", base + "/data", "GET, PUT and POST whole graphs, with ?graph=IRI or ?default."],
      ["OGC API Features", base + "/ogc", "In QGIS: Layer › Add Layer › Add WFS / OGC API Features Layer, and paste this URL."],
      ["Vector tiles", base + "/tiles/{collection}/{z}/{x}/{y}.mvt", "MapLibre, OpenLayers, Leaflet and QGIS vector tiles; the collection all gives every layer."],
      ["GraphQL", base + "/graphql", "A schema from the shapes; the GraphQL page completes queries and has examples."],
      ["REST API (JSON-LD)", base + "/api", "A resource per shape; the API page shows its OpenAPI definition and tries requests."],
      ["VoID", base + "/void", "The dataset's description, for catalogues."],
    ];
  }
  async function openDataset(name) {
    const d = $("#ds-dialog");
    try { await loadDatasets(); } catch (e) { fail(e); return; }
    const ds = byName(name);
    if (!ds) { toast("No dataset " + name, "bad"); go("datasets", true); return; }
    current = ds;
    $("#ds-title").replaceChildren(readyDot(ds), el("span", { class: "mono" }, ds.name),
      ds.alias ? el("span", { class: "chip alias" }, "alias → " + ds.target) : modeChip(ds),
      ...(ds.aliases || []).map((a) => el("span", { class: "chip alias", title: "alias" }, a)));
    $("#ds-about").replaceChildren(...(ds.title ? [el("div", { class: "ds-about-title" }, ds.title)] : []),
      ...(ds.description ? [el("p", { class: "muted" }, ds.description)] : []));
    $("#ds-about").hidden = !ds.title && !ds.description;
    // Open in: the tools, then the endpoint to copy.
    const enc = encodeURIComponent(ds.name);
    const open = (label, to, cls = "") => el("button", { class: "btn " + cls, type: "button", onclick: () => go(to + "/" + enc) }, label);
    const endpoint = location.origin + "/" + enc + "/sparql";
    $("#ds-open").replaceChildren(
      el("span", { class: "muted small", id: "ds-open-label" }, "Open in"),
      el("div", { class: "ds-open-tools", role: "group", "aria-labelledby": "ds-open-label" },
        open("Query", "query", "primary"), open("Map", "map"), open("Search", "search"), open("Records", "records"), open("Explore", "explore"), open("API", "api"), open("GraphQL", "graphql"), open("Shapes", "shapes")),
      el("button", { class: "btn ds-copy-endpoint", type: "button", title: endpoint, onclick: () => copyText(endpoint, "SPARQL endpoint") }, "Copy SPARQL endpoint"));
    // The sections.
    const list = ds.alias ? ALIAS_SECTIONS : DS_SECTIONS;
    $("#ds-nav").replaceChildren(...list.map(([k, label]) => el("button", { type: "button", class: "ds-nav-btn", id: "ds-nav-" + k, "data-section": k,
      onclick: () => showSection(ds, k) }, label)));
    const btn = (label, fn, cls = "") => el("button", { class: "btn " + cls, type: "button", onclick: fn }, label);
    const card = (h, p, button, danger) => el("div", { class: "ds-task" + (danger ? " danger" : "") },
      el("div", { class: "grow" }, el("h4", {}, h), el("p", { class: "muted small" }, p)), button);
    const group = (h, items) => { const dl = el("dl", { class: "kv" }); kv(dl, items); return el("div", { class: "ds-group" }, el("h4", {}, h), dl); };
    if (ds.alias) {
      const s = allStats["/" + ds.target] || {};
      stats($("#ds-stats"), [["Points at", ds.target], ["Triples", fmtNum(s.triples)], ["Previous", ds.previous || "–"]]);
      $("#ds-kv").replaceChildren(group("Alias", [["Target", ds.target], ["Since", fmtTime(ds.since)], ["Previous target", ds.previous || "–"], ["Mode", ds.mode]]));
      $("#swap-to").replaceChildren(...realDatasets().map((r) => el("option", { value: r.name, selected: r.name === ds.target }, r.name)));
      $("#rollback-btn").disabled = !ds.previous || !byName(ds.previous);
      $("#rollback-btn").textContent = ds.previous ? "Roll back to " + ds.previous : "Roll back";
      $("#rollback-btn").title = ds.previous ? "Swap back to " + ds.previous : "Nothing to roll back to";
      $("#ds-actions").replaceChildren(card("Remove alias", `Requests to /${ds.name} will answer 404. ${ds.target} stays attached.`, btn("Remove alias…", () => detach(ds), "danger"), true));
    } else {
      // Who may not read the figures still gets the dataset's own description (#1806).
      const s = await look("GET", "/$/stats/" + encodeURIComponent(ds.name)).then((j) => j.datasets["/" + ds.name])
        .catch(() => look("GET", "/$/datasets/" + encodeURIComponent(ds.name)).catch(() => ds));
      if (!current || current.name !== ds.name) return;
      stats($("#ds-stats"), [
        ["Triples", fmtNum(s.triples)],
        ["Graphs", fmtNum(s.graphs)],
        ["On disk", fmtBytes(s.sizeOnDisk)],
        ["Queries", fmtNum(s.queries)],
        ["Updates", fmtNum(s.updates)],
        ["Failed", fmtNum(s.RequestsBad)],
      ]);
      $("#ds-kv").replaceChildren(
        group("Storage", [["Store", s.store], ["Location", s.location], ["Attached", fmtTime(s.attached)],
          ["Last write", s.lastWrite ? fmtTime(s.lastWrite) : null], ["Last swap", s.lastSwap ? fmtTime(s.lastSwap) : null], ["Memory-mapped", fmtBytes(s.mappedBytes)]]),
        group("Features", [["Spatial index", s.spatialIndexReady ? "ready" : "building"], ["Mode", ds.mode], ["Aliases", (s.aliases || []).join(", ") || "–"]]));
      const cards = [card("Back up", "Writes an N-Quads backup to the server's backup folder; Tasks & backups shows its progress.", btn("Back up now", () => backup(ds)))];
      if (ds.store === "tripletrail" || ds.mode === "read-write") cards.push(card("Snapshot", "A consistent copy of the store in a new folder, to attach read-only or keep as a restore point.", btn("Snapshot…", () => snapshot(ds))));
      cards.push(card("Detach", "Stops serving the dataset once its running requests finish. You can also delete its files.", btn("Detach…", () => detach(ds), "danger"), true));
      $("#ds-actions").replaceChildren(...cards);
    }
    $("#ds-connect-note").replaceChildren("Every way in to ", el("span", { class: "mono" }, ds.name), ", with the clients that use it.");
    $("#ds-connect").replaceChildren(...endpoints(ds).map(([label, url, hint]) => el("li", {},
      el("div", { class: "ds-connect-label" }, label),
      el("div", { class: "grow" }, el("div", { class: "mono small ds-connect-url" }, url), el("div", { class: "muted small" }, hint)),
      copyButton(url, label + " URL"))));
    if (!ds.alias) { showLimits(ds); showChecks(ds); }
    $("#upload-msg").textContent = "";
    $("#upload-progress").hidden = true;
    if (!d.open) { adding = []; $("#upload-files").replaceChildren(); $("#upload-file").value = ""; }
    // The section in the link; else, while the dialog is open (after a swap or a load), the one shown.
    const asked = new URLSearchParams(location.search).get("section");
    showSection(ds, asked || (d.open ? dsSection : "overview"));
    if (!d.open) d.showModal();
  }
  $("#ds-dialog").addEventListener("close", () => {
    if (/\/datasets\/./.test((window.ttPath?.() ?? location.pathname))) history.replaceState(null, "", UI + "datasets");
    current = null;
    if (page === "datasets") renderDatasets();
  });

  // ---------- a dataset's limits (#18), as the limits file holds them ----------
  const LIMIT_KEYS = ["maxConcurrent", "maxQueued", "queueTimeout", "timeout", "maxTimeout", "maxRows", "maxUpload", "queryMemory", "maxDisk", "maxMemory"];
  let limitsWritten = null;
  async function showLimits(ds) {
    const form = $("#limits-form"), note = $("#limits-note");
    // Shown once this dataset's values are in it: never another's, nor empty ones.
    form.hidden = true;
    let mine;
    try {
      mine = await look("GET", "/$/limits/" + encodeURIComponent(ds.name));
    } catch (e) {
      // The section always shows now (#1211): never leave another dataset's limits in the form.
      if (current && current.name === ds.name) { form.hidden = true; note.textContent = "The limits could not be read: " + e.message; }
      return;
    }
    if (!current || current.name !== ds.name) return;
    // Without a limits file the limits are read-only here (#805).
    if (mine.editable === false) {
      form.hidden = true;
      note.textContent = "Start the server with --limits FILE to set this dataset's limits here.";
      return;
    }
    limitsWritten = mine.written || {};
    const applied = mine.applied || {};
    for (const k of LIMIT_KEYS) {
      const input = form.elements[k];
      const v = limitsWritten[k];
      input.value = v == null ? "" : String(v);
      input.placeholder = applied[k] == null ? "none" : String(applied[k]);
    }
    const s = allStats["/" + ds.name] || {};
    const used = [];
    if (s.memoryBytes != null) used.push(`memory ${fmtBytes(s.memoryBytes)}` + (applied.maxMemory ? ` of ${fmtBytes(applied.maxMemory)}` : ""));
    if (s.sizeOnDisk != null) used.push(`disk ${fmtBytes(s.sizeOnDisk)}` + (applied.maxDisk ? ` of ${fmtBytes(applied.maxDisk)}` : ""));
    note.textContent = "Empty fields take the server's default (shown greyed). Sizes take units, such as 512MiB or 10GB. Changes apply at once and are written to the limits file."
      + (used.length ? " Now: " + used.join(", ") + "." : "");
    form.hidden = false;
  }
  $("#limits-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!current) return;
    // Keys the form doesn't show stay as written.
    const entry = Object.assign({}, limitsWritten || {});
    for (const k of LIMIT_KEYS) {
      const v = e.target.elements[k].value.trim();
      if (v === "") delete entry[k];
      else entry[k] = /^\d+(\.\d+)?$/.test(v) ? Number(v) : v;
    }
    // The form stays still until it shows what was saved, so nothing typed meanwhile is lost.
    const fields = [...e.target.elements];
    for (const f of fields) f.disabled = true;
    try {
      await api("PUT", "/$/limits/" + encodeURIComponent(current.name), { body: JSON.stringify(entry), type: "application/json" });
      await loadDatasets().catch(() => {});
      await showLimits(current);
      toast("Limits of " + current.name + " saved", "ok");
    } catch (err) { fail(err); }
    finally { for (const f of fields) f.disabled = false; }
  });
  $("#limits-clear").addEventListener("click", async () => {
    if (!current) return;
    const fields = [...$("#limits-form").elements];
    for (const f of fields) f.disabled = true;
    try {
      await api("DELETE", "/$/limits/" + encodeURIComponent(current.name));
      await showLimits(current);
      toast(current.name + " takes the default limits", "ok");
    } catch (err) { fail(err); }
    finally { for (const f of fields) f.disabled = false; }
  });

  // ---------- what a dataset does with writes that break its shapes (#1662) ----------
  const checks = { form: $("#checks-form"), save: $("#checks-save"), now: $("#checks-now"), msg: $("#checks-msg") };
  let counting = null; // the count that runs, to stop when the choice or the dataset changes
  const chosenCheck = () => checks.form.elements.onViolation.value;
  /** Fills the form with the dataset's setting. */
  function showChecks(ds) {
    if (counting) counting.abort();
    checks.form.elements.onViolation.value = ds.onViolation === "refuse" ? "refuse" : "flag";
    checks.now.textContent = "";
    checks.msg.replaceChildren();
    checks.save.disabled = true;
  }
  const mayNot = (e) => e.status === 401 || e.status === 403;
  /** How many violations the dataset has now, before it starts to refuse writes: an admin's
   *  validation, by the shapes as they are. */
  async function countViolations(ds) {
    const run = (counting = new AbortController());
    const kept = " They stay as they are and block no other write: only a write that adds one is refused.";
    checks.now.textContent = "Counting the violations that the data has now… You can save without waiting.";
    let said;
    try {
      const r = await api("POST", `/$/datasets/${encodeURIComponent(ds.name)}/shapes/edit`, { params: { dry: "true", validate: "true" }, body: "{}", type: "application/json", signal: run.signal });
      const v = r.validation || {};
      if (v.status !== "done") throw new Error(v.error || "the validation failed");
      said = v.violations ? `The data has ${fmtNum(v.violations)} ${v.violations === 1 ? "violation" : "violations"} now.` + kept
        : "The data has no violations now.";
    } catch (e) {
      if (run.signal.aborted) return;
      said = mayNot(e) ? "Only an administrator of this dataset can change this."
        : "The violations could not be counted: " + e.message.replace(/\.$/, "") + ". Those the data has block no other write.";
      if (mayNot(e)) checks.save.disabled = true;
    }
    if (counting === run && current && current.name === ds.name) checks.now.textContent = said;
  }
  checks.form.addEventListener("change", () => {
    if (!current) return;
    if (counting) counting.abort();
    checks.msg.replaceChildren();
    checks.now.textContent = "";
    const changed = chosenCheck() !== (current.onViolation || "flag");
    checks.save.disabled = !changed;
    if (changed && chosenCheck() === "refuse") countViolations(current);
  });
  checks.form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!current || checks.save.disabled) return;
    const ds = current, setting = chosenCheck();
    const fields = [...checks.form.elements];
    for (const f of fields) f.disabled = true;
    checks.msg.textContent = "Saving…";
    try {
      const r = await api("POST", `/$/datasets/${encodeURIComponent(ds.name)}/on-violation`, { params: { onViolation: setting } });
      ds.onViolation = r.onViolation;
      if (current !== ds) return;
      const slow = r.slowShapes || [];
      const why = { sparql: "has a SPARQL constraint", rules: "has rules" };
      checks.msg.replaceChildren(r.onViolation === "refuse" ? "Saved. A write that adds a violation is refused from now on." : "Saved. Every write passes from now on.",
        ...(slow.length ? [el("p", {}, slow.length === 1 ? "This shape makes writes slower:" : "These shapes make writes slower:"),
          el("ul", {}, slow.map((s) => el("li", {}, el("span", { class: "mono", title: s.shape }, s.shape), " " + (why[s.reason] || s.reason))))] : []));
    } catch (err) {
      if (current === ds) checks.msg.replaceChildren(el("span", { class: "error" }, "Not saved: " + (mayNot(err) ? "only an administrator of this dataset can change this." : err.message)));
    } finally {
      for (const f of fields) f.disabled = false;
      checks.save.disabled = !current || chosenCheck() === (current.onViolation || "flag");
    }
  });

  async function backup(ds) {
    try {
      const r = await api("POST", "/$/backup/" + encodeURIComponent(ds.name));
      toast(`Backup started: ${r.file}`, "ok");
      watchTask(r.taskId);
    } catch (e) { fail(e); }
  }
  async function watchTask(id) {
    for (let i = 0; i < 3600; i++) {
      await new Promise((r) => setTimeout(r, 1000));
      const t = await api("GET", "/$/tasks/" + id).catch(() => null);
      if (t && t.finished) {
        toast(t.success ? `${t.task} of ${t.dataset} done: ${fmtNum(t.quads)} quads` : `${t.task} of ${t.dataset} failed: ${t.message || ""}`, t.success ? "ok" : "bad");
        if (page === "tasks") renderTasks();
        return;
      }
    }
  }
  async function snapshot(ds) {
    const today = new Date().toISOString().slice(0, 10).replaceAll("-", "");
    const base = serverInfo && serverInfo.location ? serverInfo.location.replace(/\/$/, "") + "/" : "";
    const target = prompt("Directory to write the snapshot to (it must not exist yet):", `${base}${ds.name}_${today}`);
    if (!target) return;
    try {
      await api("POST", `/$/datasets/${encodeURIComponent(ds.name)}/snapshot`, { params: { location: target } });
      toast("Snapshot written to " + target + ". Open it read-only from New dataset (Open a directory).", "ok");
    } catch (e) { fail(e); }
  }
  async function detach(ds) {
    const r = ds.alias
      ? await confirmDialog("Remove alias " + ds.name, `Requests to /${ds.name} will answer 404. ${ds.target} stays attached.`)
      : await confirmDialog("Detach " + ds.name, "The dataset stops being served once the requests running on it finish.", ds.location ? "Also delete its files on disk" : null);
    if (!r.ok) return;
    try {
      await api("DELETE", "/$/datasets/" + encodeURIComponent(ds.name), { params: { "delete-files": r.checked ? "true" : null } });
      toast((ds.alias ? "Removed " : "Detached ") + ds.name, "ok");
      $("#ds-dialog").close();
    } catch (e) { fail(e); }
  }
  async function swapTo(to, release) {
    if (!current) return;
    try {
      await api("POST", `/$/datasets/${encodeURIComponent(current.name)}/swap`, { params: { to, release: release ? "true" : null } });
      toast(`${current.name} now points at ${to}`, "ok");
      openDataset(current.name);
    } catch (e) { fail(e); }
  }
  $("#swap-btn").addEventListener("click", () => swapTo($("#swap-to").value, $("#swap-release").checked));
  $("#rollback-btn").addEventListener("click", () => current && current.previous && swapTo(current.previous, false));

  // "Add data" (#275): one entry for any file. RDF loads through the Graph Store Protocol, with
  // progress (fetch has none for uploads); every other format goes to the Import page, which
  // drafts its lift in the file's own vocabulary.
  const EXT_TYPES = { ttl: "text/turtle", nt: "application/n-triples", nq: "application/n-quads", trig: "application/trig", rdf: "application/rdf+xml", owl: "application/rdf+xml", xml: "application/rdf+xml", jsonld: "application/ld+json", rete: "application/octet-stream" };
  /** Whether a file is RDF: by its extension, and an .xml file by an rdf:RDF in its first bytes. */
  async function isRdf(file) {
    const ext = file.name.toLowerCase().split(".").pop();
    if (ext === "xml") {
      const head = await file.slice(0, 4096).text().catch(() => "");
      return /<rdf:RDF\b|http:\/\/www\.w3\.org\/1999\/02\/22-rdf-syntax-ns#/.test(head);
    }
    return !!EXT_TYPES[ext];
  }
  let adding = []; // [{ file, how: "rdf" | "lift" }]
  async function chooseFiles(files) {
    adding = await Promise.all([...files].map(async (file) => ({ file, how: (await isRdf(file)) ? "rdf" : "lift" })));
    $("#upload-msg").textContent = "";
    $("#upload-base-row").hidden = true;
    drawAdding();
  }
  function drawAdding() {
    $("#upload-files").replaceChildren(...adding.map((a) => el("li", {},
      el("span", { class: "grow" }, a.file.name, el("span", { class: "muted small" }, " " + fmtBytes(a.file.size))),
      el("select", { "aria-label": "How to add " + a.file.name, onchange: (e) => { a.how = e.target.value; } },
        el("option", { value: "rdf", selected: a.how === "rdf" }, "Load as RDF"),
        el("option", { value: "lift", selected: a.how === "lift" }, "Lift with Facade-X")))));
  }
  $("#upload-file").addEventListener("change", (e) => chooseFiles(e.target.files));
  {
    const drop = $("#ds-upload .add-drop");
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); chooseFiles(e.dataTransfer.files); });
  }
  /** Loads one RDF file into the dataset; resolves with the seconds it took. */
  function loadRdf(name, file) {
    return new Promise((done, failed) => {
      const ext = file.name.toLowerCase().split(".").pop();
      const type = EXT_TYPES[ext] || file.type;
      if (!type) { failed(new Error(file.name + ": unknown format: use .ttl, .nt, .nq, .trig, .rdf, .jsonld or .rete.")); return; }
      const graph = $("#upload-graph").value.trim();
      // A .rete file (#505) holds a dataset; the server knows it by its first bytes.
      const quads = type === "application/n-quads" || type === "application/trig" || ext === "rete";
      const url = new URL(`/${name}/data`, location.origin);
      if (graph) url.searchParams.set("graph", graph); else if (!quads) url.searchParams.set("default", "");
      const baseIri = $("#upload-base").value.trim();
      if (baseIri && !$("#upload-base-row").hidden) url.searchParams.set("base", baseIri);
      const xhr = new XMLHttpRequest();
      xhr.open($("#upload-method").value, url);
      xhr.setRequestHeader("Content-Type", type);
      const token = store.get(TOKEN_KEY);
      if (token) xhr.setRequestHeader("Authorization", "Bearer " + token);
      const bar = $("#upload-progress");
      bar.hidden = false; bar.value = 0;
      const started = performance.now();
      xhr.upload.onprogress = (e) => { if (e.lengthComputable) bar.value = e.loaded / e.total; $("#upload-msg").textContent = `Sending ${file.name}: ${fmtBytes(e.loaded)} of ${fmtBytes(e.total)}…`; };
      xhr.upload.onload = () => { $("#upload-msg").textContent = `Loading ${file.name} into the store…`; bar.removeAttribute("value"); };
      xhr.onload = () => {
        bar.hidden = true;
        if (xhr.status < 300) done(((performance.now() - started) / 1000).toFixed(1));
        else if (xhr.status === 400 && xhr.responseText.includes("no base address")) {
          // Relative IRIs (#2254): the field for their base address shows when a file needs it.
          $("#upload-base-row").hidden = false;
          $("#upload-base").focus();
          failed(new Error(`${file.name} has relative IRIs and no base address of its own. Give one under "Base address" and add the file again.`));
        } else failed(Object.assign(new Error(`${file.name} failed (${xhr.status}): ${xhr.responseText}`), { refusal: Kit.refusal(xhr.responseText) }));
      };
      xhr.onerror = () => { bar.hidden = true; failed(new Error(file.name + ": the upload failed: the connection was lost.")); };
      xhr.send(file);
    });
  }
  $("#upload-btn").addEventListener("click", async () => {
    if (!current || !adding.length) { $("#upload-msg").textContent = "Choose a file first."; return; }
    const name = current.name;
    const rdf = adding.filter((a) => a.how === "rdf").map((a) => a.file);
    const lift = adding.filter((a) => a.how === "lift").map((a) => a.file);
    const loaded = [];
    for (const f of rdf) {
      try { loaded.push(`${f.name} in ${await loadRdf(name, f)} s`); }
      catch (e) {
        // Refused for the shapes (#1662): the files stay chosen, the ones before it are loaded.
        const before = loaded.length ? "Loaded " + loaded.join(", ") + ". " : "";
        adding = adding.filter((a) => a.how !== "rdf" || rdf.indexOf(a.file) >= loaded.length);
        drawAdding();
        if (e.refusal) $("#upload-msg").replaceChildren(before + "Not loaded: " + f.name + ".", Kit.refusalBox(e.refusal));
        else $("#upload-msg").textContent = before + e.message;
        return;
      }
    }
    adding = [];
    $("#upload-files").replaceChildren();
    $("#upload-file").value = "";
    if (loaded.length) { $("#upload-msg").textContent = "Loaded " + loaded.join(", ") + "."; toast("Loaded " + rdf.map((f) => f.name).join(", "), "ok"); }
    if (lift.length && window.TripleTrailImport) {
      window.TripleTrailImport.take(name, lift);
      $("#ds-dialog").close();
      go("import/" + encodeURIComponent(name));
    } else if (loaded.length) openDataset(name);
  });

  // ---------- new dataset (#1480): four tiles by what you want to do, then only their fields ----------
  const newForm = $("#new-form");
  /** The backups of the last open of the dialog, newest first: { name, dataset }. */
  let newBackups = [];
  /** Whether the name was typed, so a backup's suggested name no longer replaces it. */
  let newNameTyped = false;
  const VERBS = { empty: "Create dataset", restore: "Restore", open: "Open", alias: "Add alias" };
  const newGoal = () => newForm.goal.value;
  function suggestRestoredName() {
    if (newNameTyped) return;
    const b = newBackups.find((x) => x.name === newForm.from.value);
    newForm.name.value = b && b.dataset ? b.dataset + "_restored" : "";
  }
  function showNewFields() {
    const goal = newGoal();
    for (const f of $$("[data-for]", newForm)) f.hidden = !f.dataset.for.split(" ").includes(goal);
    newForm.location.required = goal === "open";
    $("#new-submit").textContent = VERBS[goal] || "Create dataset";
    const name = newForm.name.value.trim();
    const shown = name || "name";
    const home = serverInfo && serverInfo.location ? serverInfo.location.replace(/\/$/, "") : null;
    $("#new-disk-hint").textContent = home ? `In ${home}/${shown}. Kept after a restart.` : "Kept after a restart.";
    $("#new-endpoints").replaceChildren("Letters, digits, _ . and -. Endpoints: ",
      el("span", { class: "mono" }, `/${shown}/sparql`), ", ", el("span", { class: "mono" }, `/${shown}/data`), " and the others.");
    // What will happen, in one sentence.
    const n = name || "the new dataset";
    const where = newForm.store.value === "disk"
      ? `on disk in ${home}/${name || "…"}, kept after a restart`
      : "in memory, gone when the server stops";
    const dir = newForm.location.value.trim() || "the directory";
    const summary = {
      empty: `Creates an empty, read-write dataset${name ? " " + name : ""}, ${where}.`,
      restore: `Creates ${n} from ${newForm.from.value || "the backup"}, ${where}.`,
      open: `Serves ${dir} as ${n}, ${newForm.mode.value === "read-only" ? "read-only" : "read-write"}. Nothing is copied.`,
      alias: `Adds ${n} as another name for ${newForm["alias-of"].value || "a dataset"}. Queries to /${name || "name"}/sparql go to ${newForm["alias-of"].value || "it"}.`,
    }[goal];
    // Only classes with shapes (#1481): said when chosen, as it changes what every reader shows.
    const classes = goal === "alias" ? "" : newForm.classes.value;
    const only = classes === "only" ? " Only classes with shapes are shown." : classes === "every" && goal !== "empty" ? " Every class in the data is shown." : "";
    $("#new-summary").textContent = summary ? summary + only : "";
  }
  /** Turns a tile or card off, with the reason shown in it; returns whether it is on. */
  function offerNew(input, why, reason) {
    input.disabled = !!reason;
    input.closest("label").classList.toggle("off", !!reason);
    $(why).hidden = !reason;
    return !reason;
  }
  newForm.addEventListener("change", (e) => {
    // A restore suggests <dataset>_restored from its backup, until a name is typed.
    if (e.target === newForm.from) suggestRestoredName();
    // Restore and Open keep the backup's or directory's choice of classes unless one is made (#1481).
    if (e.target.name === "goal") newForm.classes.value = ["restore", "open"].includes(newGoal()) ? "keep" : "every";
    if (e.target.name === "goal" && !newNameTyped) {
      newForm.name.value = "";
      if (newGoal() === "restore") suggestRestoredName();
    }
    showNewFields();
  });
  newForm.addEventListener("input", (e) => {
    if (e.target === newForm.name) newNameTyped = true;
    showNewFields();
  });
  $("#new-to-tasks").addEventListener("click", (e) => {
    e.preventDefault();
    $("#new-dialog").close();
    go("tasks");
  });
  $("#new-dialog").addEventListener("close", () => $("#new-btn").focus());
  $("#new-btn").addEventListener("click", async () => {
    newForm.reset();
    newNameTyped = false;
    $("#new-error").textContent = "";
    const info = serverInfo || await ifAllowed("/$/server").catch(() => null);
    if (info) serverInfo = info;
    // Without a backup directory there are no backups to list, nor a way to make one (#1501):
    // the list is not asked for (it would answer 400).
    const noDir = !!info && !info.backupDir;
    const list = noDir ? { files: [] } : await look("GET", "/$/backups-list").catch(() => ({ files: [] }));
    newBackups = (list.files || (list.backups || []).map((name) => ({ name })))
      .slice().sort((a, b) => String(b.modified || b.time || b.name).localeCompare(String(a.modified || a.time || a.name)));
    newForm.from.replaceChildren(...newBackups.map((b) => el("option", { value: b.name }, b.size != null ? `${b.name} (${fmtBytes(b.size)})` : b.name)));
    $("#new-backup-hint").textContent = serverInfo && serverInfo.backupDir ? `Backups in ${serverInfo.backupDir}, newest first.` : "Newest first.";
    const targets = realDatasets();
    newForm["alias-of"].replaceChildren(...targets.map((d) => el("option", { value: d.name }, d.name)));
    const restore = newForm.querySelector("input[name=goal][value=restore]");
    const alias = newForm.querySelector("input[name=goal][value=alias]");
    const disk = newForm.querySelector("input[name=store][value=disk]");
    $("#new-why-restore-none").hidden = noDir;
    $("#new-why-restore-dir").hidden = !noDir;
    offerNew(restore, "#new-why-restore", newBackups.length ? null : noDir ? "no backup directory" : "none");
    offerNew(alias, "#new-why-alias", targets.length ? null : "none");
    const onDisk = offerNew(disk, "#new-why-disk", !serverInfo || serverInfo.location ? null : "none");
    newForm.store.value = onDisk ? "disk" : "mem";
    newForm.mode.value = "read-only";
    newForm.classes.value = "every";
    $("#new-more").open = false;
    // An in-memory dataset keeps the setting under --location only.
    offerNew(newForm.querySelector("input[name=classes][value=only]"), "#new-why-only", !serverInfo || serverInfo.location ? null : "none");
    newForm.goal.value = "empty";
    showNewFields();
    $("#new-dialog").showModal();
    newForm.querySelector("input[name=goal]:checked").focus();
  });
  newForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    const goal = newGoal();
    const p = { name: newForm.name.value.trim() };
    if (goal === "open") { p.location = newForm.location.value.trim(); p.mode = newForm.mode.value; }
    else if (goal === "alias") p["alias-of"] = newForm["alias-of"].value;
    else {
      p.type = newForm.store.value;
      if (goal === "restore") p.from = newForm.from.value;
    }
    // "As it was" sends nothing: a restored backup or an opened directory keeps its own.
    // A new empty dataset shows every class without being told.
    const classes = goal === "alias" ? "keep" : newForm.classes.value;
    if (classes === "only" || (classes === "every" && goal !== "empty")) p.generatedShapes = String(classes === "every");
    $("#new-error").textContent = "";
    $("#new-submit").disabled = true;
    try {
      await api("POST", "/$/datasets", { params: p });
      $("#new-dialog").close();
      toast(({ empty: "Created ", restore: "Restored ", open: "Opened ", alias: "Added alias " }[goal]) + p.name, "ok");
      renderDatasets();
    } catch (err) {
      $("#new-error").textContent = err.message;
    } finally {
      $("#new-submit").disabled = false;
    }
  });

  // ---------- query: the Query page is a tool (tools/query.js, #41) ----------
  const Query = window.TripleTrailQuery;
  /** The datasets the Query page lists: the admin's list, which also refreshes the token state. */
  const listDatasets = async () => { await loadDatasets(); return datasets; };
  $("#query-ds").addEventListener("change", (e) => go("query/" + encodeURIComponent(e.target.value)));

  // Explain: the plan TripleTrail ran, with row counts and timings per step, in a dialog (the
  // Workbench's Explain). The Query page uses MatGUI's own Explain tab (#1212).
  async function explain(url, query) {
    const d = $("#explain-dialog");
    $("#explain-tree").replaceChildren(el("p", { class: "muted" }, "Running…"));
    $("#explain-stats").replaceChildren();
    d.showModal();
    try {
      const r = await api("POST", url, { body: query, type: "application/sparql-query" });
      const sp = r.spatial || {};
      stats($("#explain-stats"), [
        ["Rows", fmtNum(r.rows)],
        ["Spatial filters", fmtNum(sp.filters), sp.joins ? `${sp.joins} joins` : null],
        ["Candidates", fmtNum(sp.candidates), sp.skipped ? `${fmtNum(sp.skipped)} skipped` : null],
        ["Index lookup", sp.lookup_ms != null ? sp.lookup_ms.toFixed(1) + " ms" : "–"],
      ]);
      const plan = r.plan && (r.plan.plan || r.plan);
      const root = plan && (plan.name || plan.children) ? plan : null;
      const max = root ? maxDuration(root) : 0;
      $("#explain-tree").replaceChildren(
        root ? el("ul", {}, planNode(root, max)) : el("p", { class: "muted" }, "No plan."),
        sp.decisions && sp.decisions.length ? el("div", {}, el("h3", {}, "Spatial rewrites"), el("ul", {}, sp.decisions.map((x) => el("li", {}, x)))) : null,
        el("details", {}, el("summary", { class: "small muted" }, "Raw JSON"), el("pre", {}, JSON.stringify(r, null, 2))));
    } catch (e) {
      $("#explain-tree").replaceChildren(el("p", { class: "error" }, e.message));
    }
  }
  const durationOf = (n) => n["duration in seconds"] ?? n.duration ?? null;
  function maxDuration(n) { return Math.max(durationOf(n) || 0, ...(n.children || []).map(maxDuration)); }
  const shorten = (s) => (s.length > 160 ? s.slice(0, 157) + "…" : s);
  function planNode(n, max) {
    const dur = durationOf(n);
    const rows = n["number of results"] ?? n.rows;
    const label = n.name || "step";
    return el("li", {},
      el("span", { class: "node" },
        el("b", {}, label.split(" ")[0]),
        label.includes(" ") ? el("span", { class: "mono", title: label.length > 160 ? label : null }, shorten(label.slice(label.indexOf(" ") + 1))) : null,
        rows != null ? el("span", { class: "muted small" }, fmtNum(rows) + " rows") : null,
        dur != null ? el("span", { class: "muted small" }, (dur * 1000).toFixed(1) + " ms") : null,
        dur != null && max > 0 ? el("span", { class: "bar", style: `width:${Math.round((dur / max) * 80)}px` }) : null),
      n.children && n.children.length ? el("ul", {}, n.children.map((c) => planNode(c, max))) : null);
  }

  // ---------- tasks and backups ----------
  async function renderTasks() {
    try {
      const [tasks, backups, info] = await Promise.all([api("GET", "/$/tasks"), look("GET", "/$/backups-list").catch(() => ({ files: [] })), ifAllowed("/$/server")]);
      const list = (Array.isArray(tasks) ? tasks : tasks.tasks || []).slice().reverse();
      $("#tasks-table tbody").replaceChildren(...list.map((t) => el("tr", {},
        el("td", {}, t.task), el("td", {}, t.dataset), el("td", {}, fmtTime(t.started)), el("td", {}, t.finished ? fmtTime(t.finished) : el("span", { class: "chip" }, "running")),
        el("td", { class: "num" }, fmtNum(t.quads)),
        el("td", {}, t.finished ? el("span", { class: "name" }, el("span", { class: "dot " + (t.success ? "ok" : "bad") }), t.success ? (t.file || "ok") : t.message || "failed") : ""))));
      $("#tasks-empty").hidden = list.length > 0;
      const files = (backups.files || []).slice().reverse();
      $("#backups-table tbody").replaceChildren(...files.map((f) => el("tr", {},
        el("td", { class: "path" }, f.name), el("td", { class: "num" }, fmtBytes(f.size)), el("td", {}, fmtTime(f.modified)),
        el("td", { class: "row-actions" }, el("button", { class: "btn small", type: "button", onclick: () => restore(f.name) }, "Restore…")))));
      $("#backups-empty").hidden = files.length > 0;
      $("#backup-dir").textContent = info && info.backupDir ? "in " + info.backupDir : "";
    } catch (e) { fail(e); }
  }
  $("#tasks-refresh").addEventListener("click", renderTasks);
  async function restore(file) {
    const guess = file.replace(/_\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}.*$/, "") + "_restored";
    const name = prompt(`Restore ${file} into a new dataset named:`, guess);
    if (!name) return;
    const onDisk = serverInfo && serverInfo.location;
    try {
      await api("POST", "/$/datasets", { params: { name, from: file, type: onDisk ? "disk" : "mem" } });
      toast(`Restored ${file} as ${name}`, "ok");
    } catch (e) { fail(e); }
  }

  // ---------- server ----------
  // Only figures the server already keeps (#1223): /$/server, /$/stats and the backup list.
  // They refresh every 10 s while the page is shown and the tab visible; the backup list,
  // which reads the backup folder, only on opening the page and on Refresh.
  const SERVER_EVERY = 10000;
  const serverView = { timer: null, busy: false, prev: null, backups: null };
  /** Requests per minute between two samples of `Requests` counters (`null` without two). */
  function perMinute(prev, now, name) {
    if (!prev || prev.counts[name] == null || now.counts[name] == null) return null;
    const minutes = (now.at - prev.at) / 60000;
    return minutes > 0 ? Math.max(0, now.counts[name] - prev.counts[name]) / minutes : null;
  }
  const fmtRate = (r) => (r == null ? "–" : r < 10 ? r.toFixed(1) : fmtNum(Math.round(r)));
  const fmtShare = (hits, misses) => (hits + misses ? Math.round((100 * hits) / (hits + misses)) + " %" : "–");
  async function renderServer(opts = {}) {
    if (serverView.busy) return;
    serverView.busy = true;
    try {
      const [info, ready, st] = await Promise.all([
        ifAllowed("/$/server"),
        fetch("/$/ready?report").then((r) => r.json()).catch(() => ({})),
        look("GET", "/$/stats").catch(() => ({ datasets: {} })),
      ]);
      $("#server-body").hidden = !info;
      $("#server-refused").hidden = !!info;
      if (!info) {
        $("#server-refused").textContent = KEYS ? "This page needs an API key of the group tripletrail:admin or tripletrail:monitor." : "This page needs the admin token.";
        $("#server-updated").textContent = "";
        return;
      }
      // A server without a backup folder (no --location) has no list to ask for.
      const backups = !info.backupDir ? { files: [] }
        : opts.tick && serverView.backups ? serverView.backups
        : await api("GET", "/$/backups-list").catch(() => ({ files: [] }));
      serverView.backups = backups;
      serverInfo = info;
      const rows = Object.entries(st.datasets || {}).map(([k, d]) => ({ name: k.replace(/^\//, ""), d }));
      const now = { at: Date.now(), counts: Object.fromEntries(rows.map(({ name, d }) => [name, d.Requests])) };
      now.counts[""] = rows.reduce((a, { d }) => a + (d.Requests || 0), 0);
      const prev = serverView.prev;
      serverView.prev = now;
      const hits = rows.reduce((a, { d }) => a + (d.resultCache?.hits || 0), 0);
      const misses = rows.reduce((a, { d }) => a + (d.resultCache?.misses || 0), 0);
      const total = perMinute(prev, now, "");
      stats($("#server-stats"), [
        ["Version", info.version || "hidden", info.edition === "enterprise" ? "Enterprise" : "open core", "The TripleTrail release this server runs."],
        ["Uptime", fmtDuration(info.uptime), null, "Time since the server started."],
        ["Memory in use", fmtBytes(info.residentBytes), info.memoryLimit ? "of " + fmtBytes(info.memoryLimit) : "no limit set",
          "Resident memory of the server, against --memory-limit."],
        ["Free disk", info.location ? fmtBytes(info.freeDiskBytes) : "–", null,
          info.location ? "Free space on the file system of the dataset location." : "No dataset location: datasets live in memory."],
        ["Requests now", fmtNum(info.requestsInFlight), null, "Being answered right now, this page's own included."],
        ["Requests / min", total == null ? "measuring…" : fmtRate(total), null, "Requests to all datasets, between the last two refreshes."],
        ["Cache hits", fmtShare(hits, misses), null, "Cacheable queries answered from the result cache since the start."],
        ["Datasets", fmtNum(info.datasets.length), fmtNum(info.runningTasks) + " tasks running", "Datasets and aliases attached, and background tasks running."],
      ]);
      licenceCard(info.license);
      const lastBackup = {};
      for (const f of backups.files || []) {
        const t = f.modified ? Date.parse(f.modified) : NaN;
        if (f.dataset && !isNaN(t) && !(lastBackup[f.dataset] >= t)) lastBackup[f.dataset] = t;
      }
      const num = (v) => el("td", { class: "num" }, v);
      $("#server-datasets tbody").replaceChildren(...rows.map(({ name, d }) => el("tr", {},
        el("td", {}, el("a", { href: UI + "datasets/" + encodeURIComponent(name) }, name)),
        num(fmtNum(d.triples)), num(fmtBytes(d.sizeOnDisk)), num(fmtBytes(d.memoryBytes)),
        num(fmtRate(perMinute(prev, now, name))),
        num(d.resultCache && d.resultCache.on === false ? "off" : fmtShare(d.resultCache?.hits || 0, d.resultCache?.misses || 0)),
        el("td", {}, d.spatialIndexReady === false ? el("span", { class: "warn" }, "building") : "ready"),
        el("td", {}, d.lastWrite ? fmtAgo(Date.parse(d.lastWrite)) : "–"),
        el("td", {}, lastBackup[name] ? fmtAgo(lastBackup[name]) : info.backupDir ? "none" : "–"))));
      kv($("#server-kv"), [
        ["Started", fmtTime(info.startDateTime)],
        ["Ready", ready.ready ? "yes" : "no" + (ready.starting ? " (opening datasets)" : ready.stopping ? " (stopping)" : " (building spatial indexes)")],
        ["Query timeout", info.timeoutSeconds != null ? info.timeoutSeconds + " s" : "none"],
        ["Memory limit", info.memoryLimit ? fmtBytes(info.memoryLimit) : "none (--memory-limit)"],
        ["Worker threads", info.threads ? fmtNum(info.threads) : null],
        ["Slow query log", info.slowQueryMs != null ? "queries over " + fmtNum(info.slowQueryMs) + " ms" : "off"],
        ["Changing datasets", { "auth-config": "needs the group tripletrail:admin, or being an admin of the dataset (--auth-config)",
          "admin-token": "needs the admin token (--admin-token)" }[info.changes] || "open: anyone who reaches the server can change datasets (no --admin-token)"],
        ["Dataset location", info.location], ["Backups", info.backupDir], ["MatGUI", new URL(MATGUI, location.href).href],
      ]);
      $("#server-updated").textContent = "Updated " + new Date().toLocaleTimeString();
      tokenState();
    } catch (e) {
      if (opts.tick) $("#server-updated").textContent = "Could not refresh: " + (e.message || e);
      else fail(e);
    } finally {
      serverView.busy = false;
    }
    if (!serverView.timer) serverView.timer = setInterval(() => {
      if (page !== "server") { clearInterval(serverView.timer); serverView.timer = null; serverView.prev = null; return; }
      if (!document.hidden) renderServer({ tick: true });
    }, SERVER_EVERY);
  }
  $("#server-refresh").addEventListener("click", () => renderServer());

  // ---------- the enterprise licence (enterprise #263) ----------
  // The server gives it to admins only, and never in the open core.
  /** The features of a licence, and what stops when it no longer covers them. */
  const LICENSED = {
    sso: ["single sign-on", "Signing in with single sign-on"],
    "row-policies": ["row-level policies", "Changing row-level policies (they stay enforced)"],
    audit: ["audit log", "Starting a new audit log (one that runs goes on)"],
    review: ["reviewed shape changes", "Proposing and reviewing shape changes"],
    ai: ["managed AI assistant"], "domain-packs": ["domain packs"], workspaces: ["team workspaces"],
  };
  const days = (n) => n === 1 ? "1 day" : `${fmtNum(n)} days`;
  /** The licence's standing, as [text, class]. */
  function licenceState(l) {
    const until = l.license && l.license.expires;
    switch (l.status) {
      case "valid": return ["Valid", ""];
      case "expiring": return [l.daysLeft ? `Ends in ${days(l.daysLeft)}` : "Ends today", "warn"];
      case "grace": return [l.daysLeft ? `Ended on ${until}. Everything keeps working for ${days(l.daysLeft)} more` : `Ended on ${until}. Everything keeps working until the end of today`, "warn"];
      case "lapsed": return [`Lapsed: it ended on ${until}, and its features are off`, "bad"];
      case "missing": return ["No licence: the enterprise features are off, the open features work", ""];
      default: return [`Refused: ${l.reason || "not a licence this server accepts"}`, "bad"];
    }
  }
  function licenceCard(l) {
    $("#server-licence").hidden = !l;
    if (!l) return;
    const [text, tone] = licenceState(l);
    const own = l.license || {};
    const all = (own.features || []).includes("*");
    const covered = all ? Object.keys(LICENSED) : own.features || [];
    const stops = covered.filter((f) => LICENSED[f] && LICENSED[f][1]).map((f) => el("li", {}, LICENSED[f][1]));
    const most = [own.max_nodes != null && `${fmtNum(own.max_nodes)} server${own.max_nodes === 1 ? "" : "s"}`,
      own.max_cores != null && `${fmtNum(own.max_cores)} CPU cores per server`].filter(Boolean).join(", ");
    const rows = l.rowPolicies || {};
    kv($("#server-licence-kv"), [
      ["Standing", el("span", { class: "licence-state " + tone }, text)],
      ["Holder", own.customer], ["Licence", own.id],
      ["Valid until", own.expires],
      ["Features", all ? "all enterprise features" : covered.map((f) => (LICENSED[f] || [f])[0]).join(", ")],
      ["Covers", most],
      [l.active ? "Stops when it lapses" : "Stopped", stops.length ? el("ul", { class: "licence-stops" }, ...stops) : null],
      ["Row-level policies", rows.inUse && !rows.editable ? rows.reason : null],
      ["Audit log", l.auditLog && !l.auditLog.licensed ? l.auditLog.message.replace(/^./, (c) => c.toUpperCase()) : null],
    ]);
  }
  /** The warning over every page, closed for the browser session until the standing changes. */
  function licenceBanner(l) {
    const box = $("#licence-banner");
    const key = l && l.status + " " + (l.expires || "");
    let closed = null;
    try { closed = sessionStorage.getItem("tripletrail-licence"); } catch { /* storage off */ }
    box.hidden = !l || closed === key;
    if (box.hidden) { box.replaceChildren(); return; }
    // Into a box that shows already, so that a screen reader says it.
    box.replaceChildren(
      el("span", {}, l.warning.replace(/^./, (c) => c.toUpperCase()) + ". ", el("a", { href: UI + "server", "data-route": "" }, "Licence details")),
      el("button", { type: "button", class: "site-banner-close", "aria-label": "Dismiss the licence warning", title: "Dismiss", onclick: () => {
        box.hidden = true;
        try { sessionStorage.setItem("tripletrail-licence", key); } catch { /* storage off */ }
      } }, "×"));
  }

  // ---------- banner (--banner, #262) ----------
  // Dismissed for the browser session, until its text changes.
  const banner = document.getElementById("site-banner");
  if (banner) {
    let dismissed = null;
    try { dismissed = sessionStorage.getItem("tripletrail-banner"); } catch { /* storage off */ }
    if (dismissed === banner.dataset.text) banner.hidden = true;
    banner.querySelector(".site-banner-close").addEventListener("click", () => {
      banner.hidden = true;
      try { sessionStorage.setItem("tripletrail-banner", banner.dataset.text); } catch { /* storage off */ }
    });
  }

  // ---------- routing ----------
  let page = null;
  // The page / and /$/ui/ open (--ui-home).
  const HOME = document.documentElement.dataset.uiHome || "datasets";
  function route() {
    if (HOME !== "datasets" && /^\/\$\/ui\/(index\.html)?$/.test((window.ttPath?.() ?? location.pathname))) history.replaceState(null, "", UI + HOME + location.search + location.hash);
    const [p = HOME, arg] = (window.ttPath?.() ?? location.pathname).slice(UI.length).split("/").filter(Boolean);
    const name = arg ? decodeURIComponent(arg) : null;
    page = ["datasets", "query", "map", "search", "explore", "tasks", "server", "workbench", "access", "shapes", "import", "records", "api", "graphql"].includes(p) ? p : "datasets";
    if (page !== "workbench" && document.body.dataset.page === "workbench" && window.TripleTrailWorkbench) window.TripleTrailWorkbench.leave();
    if (page !== "map" && window.TripleTrailMap) window.TripleTrailMap.leave();
    if (page !== "explore" && window.TripleTrailExplore) window.TripleTrailExplore.leave();
    if (page !== "records" && window.TripleTrailRecords) window.TripleTrailRecords.leave();
    if (page !== "api" && window.TripleTrailApi) window.TripleTrailApi.leave();
    if (page !== "graphql" && window.TripleTrailGraphQL) window.TripleTrailGraphQL.leave();
    document.body.dataset.page = page;
    if (!(page === "datasets" && name)) for (const d of $$("dialog[open]")) if (d.id === "ds-dialog") d.close();
    for (const s of $$(".page")) s.hidden = s.id !== "page-" + page;
    for (const a of $$(".tabs a")) {
      if (a.dataset.page === page) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current");
    }
    // The tab title: the page, then the server's name (--site-name).
    const tab = $$(".tabs a").find((a) => a.dataset.page === page);
    // Tabs that do not fit are in the More menu (#549): it names the current page when that is one.
    fitTabs();
    const site = document.documentElement.dataset.siteName || "TripleTrail";
    document.title = tab ? `${tab.textContent.trim()} · ${site}` : site;
    // The Documentation button opens the guide where it shows this page.
    $("#docs-link").href = docs(window.TripleTrailContext.guidePage(page));
    if (page === "datasets") { if (!name) dsFromLink(); renderDatasets(); if (name) openDataset(name); }
    else if (page === "query") Query.render(shared, name);
    else if (page === "map") {
      if (window.TripleTrailMap) window.TripleTrailMap.render(shared, name ? [encodeURIComponent(name)] : []);
      else $("#page-map").replaceChildren(el("p", { class: "error loading" }, "The map could not be loaded."));
    }
    else if (page === "search") {
      if (window.TripleTrailSearch) window.TripleTrailSearch.render(asViewed(), name ? [encodeURIComponent(name)] : []);
      else $("#page-search").replaceChildren(el("p", { class: "error loading" }, "The search page could not be loaded."));
    }
    else if (page === "explore") {
      if (window.TripleTrailExplore) window.TripleTrailExplore.render(shared, name ? [encodeURIComponent(name)] : []);
      else $("#page-explore").replaceChildren(el("p", { class: "error loading" }, "The Explore page could not be loaded."));
    }
    else if (page === "api") {
      if (window.TripleTrailApi) window.TripleTrailApi.render(shared, name ? [encodeURIComponent(name)] : []);
      else $("#page-api").replaceChildren(el("p", { class: "error loading" }, "The API page could not be loaded."));
    }
    else if (page === "graphql") {
      if (window.TripleTrailGraphQL) window.TripleTrailGraphQL.render(shared, name ? [encodeURIComponent(name)] : []);
      else $("#page-graphql").replaceChildren(el("p", { class: "error loading" }, "The GraphQL page could not be loaded."));
    }
    else if (page === "records") {
      if (window.TripleTrailRecords) window.TripleTrailRecords.render(asViewed(), name ? [encodeURIComponent(name)] : []);
      else $("#page-records").replaceChildren(el("p", { class: "error loading" }, "The Records page could not be loaded."));
    }
    else if (page === "import") {
      if (window.TripleTrailImport) window.TripleTrailImport.render(shared, name ? [encodeURIComponent(name)] : []);
      else $("#page-import").replaceChildren(el("p", { class: "error loading" }, "The Import page could not be loaded."));
    }
    else if (page === "tasks") renderTasks();
    else if (page === "workbench") {
      const args = (window.ttPath?.() ?? location.pathname).slice(UI.length).split("/").filter(Boolean).slice(1);
      if (window.TripleTrailWorkbench) window.TripleTrailWorkbench.render(shared, args);
      else $("#page-workbench").replaceChildren(el("p", { class: "error loading" }, "The Workbench could not be loaded."));
    }
    else if (page === "shapes") {
      const args = (window.ttPath?.() ?? location.pathname).slice(UI.length).split("/").filter(Boolean).slice(1);
      if (window.TripleTrailShapes) window.TripleTrailShapes.render(shared, args);
      else $("#page-shapes").replaceChildren(el("p", { class: "error loading" }, "The Shapes page could not be loaded."));
    }
    else if (page === "access") {
      const args = (window.ttPath?.() ?? location.pathname).slice(UI.length).split("/").filter(Boolean).slice(1);
      if (window.TripleTrailAccess) window.TripleTrailAccess.render(shared, args);
      else $("#page-access").replaceChildren(el("p", { class: "error loading" }, "The access pages could not be loaded."));
    }
    else renderServer();
  }
  /** Whether the address names a dataset that is not one of `names`. A page then shows that, with
   *  the datasets there are, and opens none: an import or an edit would go into another one (#2425). */
  function unknownDataset(name, names) {
    if (!name || !names.length || names.includes(name)) return false;
    const [at, arg] = (window.ttPath?.() ?? location.pathname).slice(UI.length).split("/").filter(Boolean);
    // Another page is open by now.
    if (!arg || decodeURIComponent(arg) !== name) return true;
    page = "unknown-dataset";
    for (const tool of ["Map", "Explore", "Records", "Api", "GraphQL"]) window["TripleTrail" + tool]?.leave();
    const box = $("#page-unknown-dataset");
    const tab = $$(".tabs a").find((a) => a.dataset.page === at)?.textContent.trim() || at;
    box.replaceChildren(el("div", { class: "card empty-state", role: "alert" },
      el("h2", {}, "No dataset " + name),
      el("p", {}, "It may have been renamed or removed, or the address may have a typing error. Nothing is open."),
      el("p", {}, el("label", {}, "Open " + tab + " on ",
        el("select", { "aria-label": "Dataset", onchange: (e) => { if (e.target.value) go(at + "/" + encodeURIComponent(e.target.value)); } },
          el("option", { value: "" }, "Choose a dataset"),
          names.filter((n) => !n.startsWith("$")).map((n) => el("option", { value: n }, n)))))));
    for (const s of $$(".page")) s.hidden = s !== box;
    return true;
  }
  // ---------- share: a link that opens the same view ----------
  // Every page keeps what it shows in its link (the Map its position, layers and filters, the
  // Search page its model, Explore what is open, Shapes the shape picked), so the link is the
  // view. The Query page's link carries MatGUI's tab: the query, its title and the result view,
  // never the request headers (they hold the admin token or a "view as").
  function shareLink() {
    const url = new URL(location.href);
    if (page === "query") {
      const yasgui = Query.matgui();
      const tab = yasgui && yasgui.getTab();
      const name = Query.current();
      if (name && !name.startsWith(Query.WS)) url.pathname = UI + "query/" + encodeURIComponent(name);
      url.search = "";
      if (tab) {
        if (tab.getQuery()) url.searchParams.set("query", tab.getQuery());
        if (tab.getName()) url.searchParams.set("tabTitle", tab.getName());
        const settings = tab.getPersistedJson && tab.getPersistedJson().yasr && tab.getPersistedJson().yasr.settings;
        if (settings && settings.selectedPlugin) url.searchParams.set("outputFormat", settings.selectedPlugin);
      }
    }
    return url.href;
  }
  $("#share-btn").addEventListener("click", () => copyText(shareLink(), "Link"));

  // What the Workbench (workbench.js) uses of this page.
  viewAsBanner();
  // The dataset a page opens on when its link names none and the viewer has not picked one:
  // the server's --default-dataset when the viewer may see it, else the first.
  const defaultDataset = () => document.documentElement.dataset.defaultDataset || "";
  // Where the documentation is (--docs-url, #1222): the one base of every guide link. A link
  // with `data-docs="guide/…"` gets its address from it.
  const DOCS = (document.documentElement.dataset.docsUrl || "https://docs.tripletrail.eu").replace(/\/+$/, "");
  const docs = (path) => DOCS + "/" + String(path || "").replace(/^\/+/, "");
  for (const a of document.querySelectorAll("a[data-docs]")) a.href = docs(a.dataset.docs);
  const preferred = (names) => (defaultDataset() && names.includes(defaultDataset()) ? defaultDataset() : names[0]);
  // Where the tools find the server's resources, the vendor files and the other pages (#41).
  const ctx = window.TripleTrailContext.create({ base: window.TT_BASE || "", matgui: MATGUI, assets: document.documentElement.dataset.assets, queryStore: "tripletrail-ui" });
  // The admin reads with no shapes profile: its fetch is the browser's (#1401).
  /** Whether `url` is this server's own: the token and "view as" go with a tool's request only
   *  there, not to another address a tool is given (a query tab's endpoint, a definition's server). */
  function ownAddress(url) {
    // No address, no headers: a caller that cannot name where its request goes gets none.
    if (url == null) return false;
    try { return new URL(String(url), location.href).origin === location.origin; } catch (e) { return false; }
  }
  const shared = { ctx, listDatasets, fetch: (url, opts) => fetch(url, opts), profiled: (url) => url, requestHeaders: (url) => (ownAddress(url) ? viewAs.headers() : {}), applyTheme, preferred, unknownDataset, docs, credential, api, el, toast, fail, go, copyText, copyButton, withCopy, store, viewAs, TOKEN_KEY, ApiError, openToken, confirmDialog, fmtNum, fmtBytes, fmtTime, explain: (url, q) => explain(url, q), who };
  /** What Records and Search use of this page. While the admin views as someone (#2629) they read
   *  as that caller, and are `readOnly`: a change made there would be made in the other's name.
   *  The list of datasets stays the admin's, as on the map and Explore. Each caller viewed gets an
   *  object of their own, by which a page knows that what it keeps is not theirs. */
  function asViewed() {
    if (!viewAs.get()) return shared;
    const look = Kit.client({ headers: viewAs.headers });
    viewed ||= { ...shared, readOnly: true, api: (method, path, options) => (path === ctx.datasets ? api : look)(method, path, options) };
    return viewed;
  }
  window.addEventListener("popstate", route);
  // Tabs that do not fit the top bar go into a More menu at the end of the row (#549), last tab
  // first, so none runs under the search box. On narrow screens (the CSS puts the tabs on a row of
  // their own that scrolls) the menu is not used. The fit is checked again when the bar or the row
  // changes size, tabs show or hide (after sign-in, say) and fonts load.
  const moreBox = $("#tabs-more"), moreBtn = $("#tabs-more-btn"), moreList = $("#tabs-more-list");
  const narrow = window.matchMedia("(max-width: 760px)");
  function closeMore(focus) {
    if (!moreList || moreList.hidden) return;
    moreList.hidden = true;
    moreBtn.setAttribute("aria-expanded", "false");
    if (focus) moreBtn.focus();
  }
  function fitTabs() {
    const nav = document.querySelector(".tabs");
    if (!nav || !moreBox) return;
    const tabs = [...nav.querySelectorAll(":scope > a")];
    for (const a of tabs) a.classList.remove("in-more");
    moreBox.hidden = true;
    const shown = tabs.filter((a) => !a.hidden);
    if (!narrow.matches && nav.scrollWidth > nav.clientWidth + 0.5) {
      moreBox.hidden = false;
      for (let i = shown.length - 1; i > 0 && nav.scrollWidth > nav.clientWidth + 0.5; i--) shown[i].classList.add("in-more");
    }
    const moved = shown.filter((a) => a.classList.contains("in-more"));
    if (!moved.length) { moreBox.hidden = true; closeMore(); }
    const current = moved.find((a) => a.getAttribute("aria-current") === "page");
    const name = current ? current.textContent.trim() : "More";
    if (moreBtn.firstElementChild.textContent !== name) moreBtn.firstElementChild.textContent = name;
    moreBtn.classList.toggle("current", !!current);
    moreBtn.title = current ? `${name}, and more pages` : "More pages";
    moreList.replaceChildren(...moved.map((a) => {
      const copy = a.cloneNode(true);
      copy.classList.remove("in-more");
      return copy;
    }));
    if (narrow.matches) Kit.showCurrentTab(nav);
  }
  moreBtn?.addEventListener("click", () => {
    if (!moreList.hidden) return closeMore();
    moreList.hidden = false;
    moreBtn.setAttribute("aria-expanded", "true");
  });
  moreBtn?.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { e.preventDefault(); if (moreList.hidden) moreBtn.click(); moreList.querySelector("a")?.focus(); }
  });
  moreList?.addEventListener("keydown", (e) => {
    const links = [...moreList.querySelectorAll("a")], i = links.indexOf(document.activeElement);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); links[(i + (e.key === "ArrowDown" ? 1 : links.length - 1)) % links.length]?.focus(); }
  });
  moreList?.addEventListener("click", (e) => { if (e.target.closest("a")) closeMore(); });
  document.addEventListener("click", (e) => { if (moreBox && !moreBox.contains(e.target)) closeMore(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && moreList && !moreList.hidden) closeMore(true); });
  moreBox?.addEventListener("focusout", (e) => { if (e.relatedTarget && !moreBox.contains(e.relatedTarget)) closeMore(); });
  // The bar's size and the tab row's both count: the search box shows after the page has loaded.
  if (window.ResizeObserver) {
    const watch = new ResizeObserver(() => fitTabs());
    for (const e of document.querySelectorAll(".topbar, .topbar .tabs, #top-search")) watch.observe(e);
  } else window.addEventListener("resize", fitTabs);
  const tabsNav = document.querySelector(".tabs");
  if (window.MutationObserver && tabsNav) new MutationObserver(() => fitTabs()).observe(tabsNav, { subtree: true, attributes: true, attributeFilter: ["hidden"] });
  narrow.addEventListener?.("change", fitTabs);
  document.fonts?.ready.then(fitTabs);
  // MatGUI keeps its share links and map position in the URL's hash, so pages are paths.
  function go(path, replace) {
    const url = UI + path;
    if (url !== (window.ttPath?.() ?? location.pathname)) history[replace ? "replaceState" : "pushState"](null, "", url);
    route();
  }
  document.addEventListener("click", (e) => {
    const a = e.target.closest("a[data-route]");
    if (!a || e.ctrlKey || e.metaKey || e.shiftKey || e.button !== 0) return;
    e.preventDefault();
    const href = a.getAttribute("href");
    go((window.ttPath?.(href) ?? href).slice(UI.length));
  });

  applyTheme();
  Kit.skipLink();
  tokenState();
  ssoLoaded = loadSso().catch(() => null);
  pollReady();
  setInterval(pollReady, 5000);
  loadDefaults().finally(route);
})();
