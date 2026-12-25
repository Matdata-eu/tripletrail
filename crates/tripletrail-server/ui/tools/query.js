// The Query page (#41): MatGUI on a dataset's SPARQL endpoint, with the dataset's example
// queries and default query text, a Workbench workspace too ("workspace:<id>"). A tool: it
// takes the server's paths, MatGUI's address and where MatGUI keeps its tabs from the context
// (`ui.ctx`), the datasets and the request headers from the page that shows it. An ES
// module: the shell calls its `render(ui, name)`.
import { t } from "../core/text.js";
import { refusal, refusalBox } from "../core/kit.js";


const $ = (sel, root = document) => root.querySelector(sel);
const SEEDED_KEY = "tripletrail-query-seeded"; // the Query page's first visit is over
let ui = null;
let datasets = [];
let yasgui = null;
const byName = (n) => datasets.find((d) => d.name === n);

/** The Geo tab's backgrounds in the tools app (#1439): the base maps of its Map page (those of
 *  the tools configuration, else the server's) and none, without MatGUI's own list or tile
 *  overlays, whose hosts the app's CSP refuses. `null` elsewhere (the admin UI): MatGUI's own. */
function geoOptions() {
  if (ui.ctx.app !== "tools") return null;
  const own = Array.isArray(ui.basemaps);
  // The tools configuration's credits are text; the server's are the Map page's, as given.
  const text = (s) => String(s || "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const basemaps = {};
  for (const b of (own ? ui.basemaps : ui.serverBasemaps || []).filter((b) => b && b.tiles)) {
    let name = b.title || "Base map";
    for (let i = 2; basemaps[name]; i++) name = `${b.title || "Base map"} (${i})`;
    const options = { attribution: own ? text(b.attribution) : b.attribution || "", maxZoom: b.maxzoom ?? 19 };
    // Made when the Geo tab draws: MatGUI loads Leaflet (window.L) with the tab.
    basemaps[name] = () => window.L.tileLayer(b.tiles, options);
  }
  const none = "None";
  basemaps[none] = () => window.L.layerGroup();
  return { basemaps, defaultBasemap: Object.keys(basemaps)[0], tileOverlays: {} };
}

/** Gives the Geo tab of each results view [[geoOptions]]. MatGUI hands a tab's results view
 *  no options of the Yasgui's own for its plugins, so they go on MatGUI's Geo plugin: a kind
 *  of it that takes them, in its place, before the first tab is made. */
function useOwnBackgrounds() {
  const plugins = window.Yasgui?.Yasr?.plugins;
  const options = geoOptions();
  if (!plugins || !plugins.Geo || plugins.Geo.tripletrail || !options) return;
  const Geo = plugins.Geo;
  plugins.Geo = class extends Geo {
    constructor(yasr) {
      super(yasr);
      this.options = { ...this.options, ...options };
    }
  };
  plugins.Geo.tripletrail = true;
}

let matguiLoading = null;
function loadMatgui() {
  if (window.Yasgui) return Promise.resolve();
  if (!matguiLoading) {
    matguiLoading = new Promise((resolve, reject) => {
      const s = ui.el("script", { src: ui.ctx.matgui + "yasgui.min.js" });
      s.onload = resolve;
      s.onerror = () => reject(new Error(t("query.matguiFailed", { url: ui.ctx.matgui })));
      document.head.append(s);
    });
  }
  return matguiLoading;
}

// A SPARQL update's answer is the server's HTML page (as Fuseki's, for other clients): no
// result view draws it, so MatGUI would show its "Could not render results with the Table
// plugin" banner over the raw HTML. This view draws that answer as one line instead (#995).
// An update that fails is an error answer, which MatGUI's own error view keeps.
function registerUpdateResult() {
  const Yasr = window.Yasgui && window.Yasgui.Yasr;
  if (!Yasr || Yasr.plugins.updateResult) return;
  class UpdateResult {
    constructor(yasr) { this.yasr = yasr; this.priority = 15; this.hideFromSelection = true; }
    canHandleResults() {
      const r = this.yasr.results;
      if (!r || r.hasError()) return false;
      if (!/text\/html/.test(r.getContentType() || "")) return false;
      return /Update succeeded/.test(r.getOriginalResponseAsString() || "");
    }
    draw() {
      this.yasr.resultsEl.append(ui.el("p", { class: "update-result", role: "status" }, t("query.updateSucceeded")));
    }
    getIcon() { return ui.el("span"); }
  }
  Yasr.registerPlugin("updateResult", UpdateResult);
  // An update refused for the shapes (#1662): what it would break, in place of the answer as
  // sent. The editor keeps the update.
  Yasr.defaults.errorRenderers = [...(Yasr.defaults.errorRenderers || []), async (error) => {
    const refused = refusal(error.text);
    return refused ? refusalBox(refused) : undefined;
  }];
}

// What the server says about an answer besides its rows (#1763: geometries in two coordinate
// systems that an st: function did not compare), above the results until the next run.
const warned = new WeakSet(); // the editors listened to
function showWarnings(tab) {
  const root = () => tab.getYasr()?.rootEl;
  const clear = () => root()?.querySelectorAll(".query-warning").forEach((e) => e.remove());
  clear();
  const editor = tab.getYasqe();
  if (!editor || warned.has(editor)) return;
  warned.add(editor);
  editor.on("queryResponse", (_, response) => {
    clear();
    const text = response?.headers?.get?.("TripleTrail-Warning");
    if (text) root()?.querySelector(".yasr_results")?.before(ui.el("p", { class: "query-warning", role: "status" }, t("query.warning", { text })));
  });
}

// `/{ds}/sparql` takes queries only, as Fuseki's does: an update in a tab on one of this
// server's endpoints goes to `/update` beside it. An endpoint typed in a tab is left as it is.
const updating = new WeakSet(); // the editors that do so
function sendUpdatesToUpdate(tab) {
  const editor = tab?.getYasqe?.();
  if (!editor || updating.has(editor)) return;
  updating.add(editor);
  const own = editor.config.requestConfig;
  editor.config.requestConfig = (asker) => {
    const config = typeof own === "function" ? own(asker) : own;
    if (asker.getQueryMode() !== "update") return config;
    const endpoint = tab.getEndpoint();
    const names = [...datasets.map((d) => d.name), ...(workspaceOpen ? [workspaceOpen] : [])];
    return names.some((n) => endpointOf(n) === endpoint)
      ? { ...config, endpoint: endpoint.replace(/\/sparql$/, "/update") } : config;
  };
}
/** MatGUI has one address for the queries it saves in a dataset, to read and write them: the
 *  dataset's own, `/{ds}`, which takes both, where its settings name this server's `/sparql`. */
function saveQueriesInDataset() {
  const config = yasgui.persistentConfig;
  const kept = config.getWorkspaces;
  const own = (endpoint) => datasets.some((d) => endpointOf(d.name) === endpoint);
  config.getWorkspaces = function () {
    return kept.call(this).map((w) => (own(w.endpoint) ? { ...w, endpoint: w.endpoint.replace(/\/sparql$/, "") } : w));
  };
}

// A Workbench workspace is queried as "workspace:<id>" (from the Workbench's Open in MatGUI).
const WS = "workspace:";
const serviceOf = (name, service) => name.startsWith(WS)
  ? ui.ctx.workspace(name.slice(WS.length), service)
  : "/" + encodeURIComponent(name) + "/" + service;
// Where the endpoint is for the page (the base path, #588; a static bundle's server, #47).
const endpointOf = (name) => new URL(window.ttUrl?.(serviceOf(name, "sparql")) ?? serviceOf(name, "sparql"), location.href).href;
/** The endpoint MatGUI is about to query: it asks for the headers with itself (its current
 *  tab runs the query) or with the editor of the tab that runs it. */
function endpointOfEditor(asker) {
  try {
    let tab = asker && typeof asker.getTab === "function" ? asker.getTab() : yasgui && yasgui.getTab();
    if (tab && asker && typeof asker.getTab !== "function" && tab.getYasqe() !== asker) {
      tab = Object.values(yasgui._tabs || {}).find((t) => t && t.getYasqe() === asker) || null;
    }
    return tab ? tab.getEndpoint() : undefined;
  } catch (err) { return undefined; }
}
let workspaceOpen = null; // the workspace last opened in the Query page
async function render(shared, name) {
  ui = shared;
  try { datasets = await ui.listDatasets(); } catch (e) { ui.fail(e); }
  const sel = $("#query-ds");
  if (name && name.startsWith(WS)) workspaceOpen = name;
  const known = (n) => byName(n) || (n && n === workspaceOpen);
  if (!name || !known(name)) name = (known(sel.value) && sel.value) || ui.preferred(datasets.map((d) => d.name));
  sel.replaceChildren(...datasets.map((d) => ui.el("option", { value: d.name, selected: d.name === name }, d.alias ? `${d.name} → ${d.target}` : d.name)),
    workspaceOpen ? ui.el("option", { value: workspaceOpen, selected: workspaceOpen === name }, t("query.workspace", { id: workspaceOpen.slice(WS.length, WS.length + 8) })) : null);
  const ds = byName(name);
  $("#query-mode").textContent = ds ? (ds.alias ? t("query.alias") : "") + (ds.mode || "") : name && name.startsWith(WS) ? t("query.workspaceMode") : "";
  $("#query-mode").className = "chip" + ((ds && ds.mode === "read-only") || (name && name.startsWith(WS)) ? " ro" : "");
  if (!ds && !(name && name.startsWith(WS))) { $("#yasgui").replaceChildren(ui.el("p", { class: "muted loading" }, t("query.noDataset"))); return; }
  try { await loadMatgui(); } catch (e) { $("#yasgui").replaceChildren(ui.el("p", { class: "error loading" }, e.message)); return; }
  if (!yasgui) {
    $("#yasgui").replaceChildren();
    registerUpdateResult();
    useOwnBackgrounds();
    yasgui = new window.Yasgui($("#yasgui"), {
      // The caller's headers go with a query to this server only, not to an endpoint typed in a
      // tab (#44): MatGUI asks with the editor of the tab that runs it.
      requestConfig: { endpoint: endpointOf(name), method: "POST", headers: (asker) => ui.requestHeaders(endpointOfEditor(asker)) },
      copyEndpointOnNewTab: true,
      // The admin UI's tabs, or the tools app's own (#41): the context says which.
      persistenceId: ui.ctx.queryStore,
      // One introduction to the web UI (#899): the server's tour covers this page, so
      // MatGUI's own does not open over Run on a first visit. Its help menu still has it.
      quickStartOnFirstVisit: false,
      endpointCatalogueOptions: { getData: () => datasets.map((d) => ({ endpoint: endpointOf(d.name) })) },
    });
    saveQueriesInDataset();
    ui.applyTheme();
    yasgui.on("queryBefore", (_, tab) => { sendUpdatesToUpdate(tab); showWarnings(tab); });
    yasgui.on("tabSelect", () => setTimeout(() => { sendUpdatesToUpdate(yasgui.getTab()); syncSelectFromTab(); }));
    // A shared link's query is in a tab now: the link loses it, so a reload adds no other.
    if (new URLSearchParams(location.search).has("query")) history.replaceState(null, "", location.pathname + location.hash);
  }
  // A query another page opened here (the Search page's "Open in Query"), in a new tab.
  let pending = null;
  try { pending = sessionStorage.getItem("tripletrail-open-query"); sessionStorage.removeItem("tripletrail-open-query"); } catch (e) { /* none */ }
  if (pending) {
    yasgui.addTab(true);
    const t = yasgui.getTab();
    if (t) t.setQuery(pending);
  }
  const tab = yasgui.getTab();
  sendUpdatesToUpdate(tab); // also for what "copy as curl" gives
  if (tab && tab.getEndpoint() !== endpointOf(name)) tab.setEndpoint(endpointOf(name));
  showExamples(name);
}

// ---------- the dataset's example queries and default query text (--examples, --default-query) ----------
const examplesOf = new Map(); // dataset → its answer, once
let matguiDefault = null; // MatGUI's own text of a new tab
async function fetchExamples(name) {
  if (name.startsWith(WS)) return { examples: [], defaultQuery: null };
  if (!examplesOf.has(name)) {
    examplesOf.set(name, (async () => {
      const headers = { "X-TripleTrail-Client": "ui", ...ui.requestHeaders(serviceOf(name, "examples")) };
      try {
        const r = await fetch(serviceOf(name, "examples"), { headers });
        if (r.ok) return await r.json();
      } catch (e) { /* none */ }
      return { examples: [], defaultQuery: null };
    })());
  }
  return examplesOf.get(name);
}
function openExample(name, example) {
  yasgui.addTab(true, { name: example.title });
  const t = yasgui.getTab();
  if (!t) return;
  t.setEndpoint(endpointOf(name));
  t.setQuery(example.query);
}
async function showExamples(name) {
  const { examples = [], defaultQuery = null } = await fetchExamples(name);
  if ($("#query-ds").value !== name && !(name.startsWith(WS) && name === workspaceOpen)) return;
  // A new tab starts with the dataset's default query text, or MatGUI's.
  if (matguiDefault === null) matguiDefault = yasgui.config.yasqe.value ?? "";
  yasgui.config.yasqe.value = defaultQuery ?? matguiDefault;
  const sel = $("#query-examples");
  sel.replaceChildren(ui.el("option", { value: "" }, t("query.examples")),
    ...examples.map((e, i) => ui.el("option", { value: String(i) }, e.title)));
  sel.hidden = examples.length === 0;
  sel.onchange = () => {
    const e = examples[Number(sel.value)];
    sel.value = "";
    if (e) openExample(name, e);
  };
  // A viewer's first visit: the default query in the first tab, and the examples as tabs.
  // Only once something was seeded, so a dataset given examples later still seeds them.
  if (ui.store.get(SEEDED_KEY) || (defaultQuery == null && !examples.length)) return;
  ui.store.set(SEEDED_KEY, "1");
  const first = yasgui.getTab();
  if (defaultQuery != null && first && first.getQuery() === matguiDefault) first.setQuery(defaultQuery);
  for (const e of examples.slice(0, 5)) openExample(name, e);
  if (first && examples.length) yasgui.selectTabId(first.getId());
}
function syncSelectFromTab() {
  const tab = yasgui && yasgui.getTab();
  if (!tab) return;
  const m = tab.getEndpoint().match(/\/([^/]+)\/sparql$/);
  if (m && byName(decodeURIComponent(m[1])) && $("#query-ds").value !== decodeURIComponent(m[1])) {
    history.replaceState(null, "", ui.ctx.link("query", decodeURIComponent(m[1])) + location.hash);
    render(ui, decodeURIComponent(m[1]));
  }
}

/** MatGUI, once the page has made it (the theme and the share link read its tabs). */
const matgui = () => yasgui;
/** The dataset or workspace the page queries. */
const current = () => $("#query-ds").value;

export { render, matgui, current, WS };
