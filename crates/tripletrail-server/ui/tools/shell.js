// The tools app at /~/ (#1334): a start page (a dataset and a search box), and the tools
// (search, map, explore, describe, query, api, graphql) of a dataset at /~/{ds}/{tool}, with a header that
// names them. It gives the tools what the admin UI gives them (`ui`), with a context of its
// own: links between the tools stay under /~/, MatGUI keeps the tools' query tabs apart, and
// the admin pages are linked only when the server has the admin UI. Requests carry no admin
// token: the app shows what the caller may read. It asks for nothing under /$/ (#1335): its
// files are at /~/assets/{version}/ and its datasets in /~/config.json. An ES module, which
// the page loads.
import * as Context from "../core/context.js";
import * as Kit from "../core/kit.js";
import * as Query from "./query.js";
import * as MapTool from "./map.js";
import * as Search from "./builder.js";
import * as Explore from "./explore.js";
import * as Api from "./api.js";
import * as GraphQL from "./graphql.js";
import * as SignIn from "./sign-in.js";

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
const { el, toast, store } = Kit;
const root = document.documentElement;
const enc = encodeURIComponent;
const TOOLS = Context.TOOLS;
const TITLES = { search: "Search", map: "Map", explore: "Explore", describe: "Describe", query: "Query", api: "API", graphql: "GraphQL" };
const UI = "/~/";
const DS_KEY = "tripletrail-tools-dataset"; // the dataset last opened
const THEME_KEY = "tripletrail-theme";

// An embedded view (`?embed=1`, #47), framed by another site that --frame-ancestors names:
// no header or footer, anonymous (no key is read, sent or asked for), and every link the app
// follows keeps the view embedded.
const EMBED = root.hasAttribute("data-embed");
if (EMBED) SignIn.disable();
/** `url`, an address of this app's, with `embed=1` in its query; other addresses as they are. */
function embedded(url) {
  const u = new URL(String(url), location.href);
  if (u.origin !== location.origin || u.searchParams.get("embed") === "1") return url;
  u.searchParams.set("embed", "1");
  return u.pathname + u.search + u.hash;
}

const ctx = Context.create({
  base: window.TT_BASE || "",
  app: "tools",
  ui: UI,
  admin: root.dataset.admin || "",
  assets: root.dataset.assets || undefined,
  matgui: root.dataset.matgui || undefined,
  // MatGUI keeps no query tabs or history once a key is signed in (#44).
  // An embedded view keeps none either: it shows what its link says.
  queryStore: SignIn.key() || EMBED ? null : "tripletrail-tools",
  // Nothing under /$/ (#1335): the datasets come from the app's public config.
  server: "",
  datasets: UI + "config.json",
  embed: EMBED,
});
if (EMBED) {
  // The tools also write their state into the address themselves: it stays embedded.
  for (const name of ["pushState", "replaceState"]) {
    const write = history[name].bind(history);
    history[name] = (state, title, url) => write(state, title, url == null ? url : embedded(url));
  }
}
/** Asks for a key (#44): when a request was refused for want of one, or the key was refused.
 *  With browser sign-in (single sign-on, enterprise#15), the dialog offers it too, and when it
 *  is the only way in and no key is in use, the browser goes through it at once. */
function signIn(message, { back = here(), ask = false } = {}) {
  // An embedded view signs in nowhere (#1362), single sign-on included.
  if (EMBED) return;
  if (!ask && !SignIn.key() && sso.length === 1 && !session && SignIn.away(back, sso[0].login)) return;
  SignIn.dialog({ el, message, sso: sso.map((c) => ({ name: c.name, href: SignIn.loginUrl(c.login, back) })), check: async (k) => {
    // The app's config says whether the key named someone: one that does not gets an empty list.
    const config = await Kit.client({ headers: () => ({ ...SignIn.headers(), Authorization: "Bearer " + k }) })("GET", ctx.datasets);
    if (!config.signedIn) throw new Kit.ApiError(401, "Unknown API key");
  } });
}
/** A 401 on a data call asks for a key again, and the page stays where it is; signed in with
 *  single sign-on, the session has ended: the browser signs in again and comes back here. */
function unauthorized() {
  // An embedded view reads anonymously and asks for no key.
  if (EMBED) { toast("This needs a key, so it cannot be shown here.", "bad"); return; }
  if (session && !SignIn.key() && sso.length && SignIn.away(here(), sso[0].login)) return;
  signIn(SignIn.key() ? "This server refused your key: it may have expired. Sign in again." : "This needs a key: sign in to read it.");
}
/** The page's address, to come back to after signing in. */
const here = () => location.pathname + location.search + location.hash;
// The server's browser sign-ins, from the config (enterprise#15), and whether this browser
// is signed in with one.
let sso = [];
let session = false;
let signOutUrl = "";
// Whether the server lets a caller without credentials read: without, a page loaded again
// after Sign out would go through the sign-in at once (enterprise#200).
let anonymous = true;
const api = Kit.client({ headers: SignIn.headers, unauthorized });
const fail = (e) => (e && e.status === 401 ? unauthorized() : toast(e.message || String(e), "bad"));
/** `p` (the page's own path by default) without the base path. */
const path = (p = location.pathname) => (window.ttPath?.(p) ?? p);

// ---------- theme: auto, light or dark, shared with the admin UI and MatGUI ----------
const media = matchMedia("(prefers-color-scheme: dark)");
const THEME_DEFAULT = root.dataset.uiTheme || "auto";
function applyTheme() {
  const yasgui = Query.matgui();
  const pref = store.get(THEME_KEY) || THEME_DEFAULT;
  const theme = pref === "auto" ? (media.matches ? "dark" : "light") : pref;
  root.setAttribute("data-theme", theme);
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
Kit.skipLink();

// ---------- the datasets the caller may read ----------
let datasets = null;
let signedIn = false;
// A static bundle of the tools (#47) reads from a server elsewhere: it says so when that
// server does not answer, or speaks another version of the tools API.
const BUNDLE = window.TT_BUNDLE;
function bundleNote(text) {
  $("#main").prepend(el("p", { class: "tools-bundle-note", role: "alert" }, text));
}
async function listDatasets() {
  let config;
  try {
    config = await api("GET", ctx.datasets);
  } catch (e) {
    if (BUNDLE && e.status !== 401 && e.status !== 429) {
      bundleNote(`The server at ${BUNDLE.endpoint} did not answer the tools (${BUNDLE.error || e.message || e}). ` +
        `Check the endpoint in config.json, that the server serves the tools (serve --ui tools) and that it allows this site (--cors ${location.origin}).`);
    }
    throw e;
  }
  if (BUNDLE && config.api !== BUNDLE.api) {
    bundleNote(`These tools (${BUNDLE.version}, tools API ${BUNDLE.api}) do not match the server at ${BUNDLE.endpoint} ` +
      `(${config.version || "unknown version"}, tools API ${config.api ?? "none"}): some of them may not work. Use the tools of the server's release.`);
  }
  signedIn = !!config.signedIn;
  sso = Array.isArray(config.signIn) ? config.signIn : [];
  session = !!config.session && !!config.signOut;
  signOutUrl = config.signOut || "";
  anonymous = config.anonymous !== false;
  signInButton();
  datasets = (config.datasets || []).filter((d) => !d.name.startsWith("$"));
  // The map's base maps, when the tools configuration names them (#45).
  shared.basemaps = Array.isArray(config.basemaps) ? config.basemaps : null;
  // The server's own, for the Query page's Geo tab when the tools configuration names none (#1439).
  shared.serverBasemaps = Array.isArray(config.serverBasemaps) ? config.serverBasemaps : [];
  shared.mapViews = config.mapViews || {};
  DEFAULT_DATASET = config.default || "";
  return datasets;
}
// ---------- apps of their own (#1376) ----------
/** The dataset whose own app this page is (`alone: true` in --tools-config), or null. */
let home = null;
const isAlone = (ds) => !!(datasets || []).find((x) => x.name === ds && x.alone);
/** The datasets a page offers: on a dataset's own app that one only, else the shared app's,
 *  which leave out the apps of their own (reached only by their own link). */
const inScope = (list) => list.filter((d) => (home ? d.name === home : !d.alone));
/** The app's config for the tools, with only the datasets in scope: their own pickers offer
 *  no other dataset. */
async function scopedApi(method, url, opts) {
  const r = await api(method, profiled(url), opts);
  return method === "GET" && url === ctx.datasets && r && Array.isArray(r.datasets)
    ? { ...r, datasets: inScope(r.datasets) } : r;
}
/** The shapes profile the app reads dataset `ds` with (`profile` in --tools-config, #1401). */
const profileOf = (ds) => (datasets || []).find((x) => x.name === ds)?.profile || null;
const profiled = (url) => Kit.profiled(url, profileOf, ctx.base);
const toolsFetch = Kit.fetcher(profileOf, ctx.base);
/** Where the brand and "Back to the tools" lead: a dataset's own app stays on it. */
function homeLinks() {
  const first = home && TOOLS.find((t) => has(home, t));
  const href = first ? ctx.link(first, home) : UI;
  for (const a of $$("a.brand, #page-missing a[data-route]")) a.href = href;
}
/** Whether dataset `ds` has `tool` in the app (`--tools-config`, #45): every tool unless the
 *  configuration names its tools. */
function has(ds, tool) {
  const d = (datasets || []).find((x) => x.name === ds);
  return !!d && (!Array.isArray(d.tools) || d.tools.includes(tool));
}
// The dataset to open on, from the config: only one the caller may read (#45).
let DEFAULT_DATASET = "";
/** The dataset a page opens on when its link names none: the last one opened, else the
 *  server's --default-dataset, else the first. */
function preferred(names) {
  const last = store.get(DS_KEY);
  if (last && names.includes(last)) return last;
  return DEFAULT_DATASET && names.includes(DEFAULT_DATASET) ? DEFAULT_DATASET : names[0];
}
const DOCS = (root.dataset.docsUrl || "https://docs.tripletrail.eu").replace(/\/+$/, "");
const docs = (p) => DOCS + "/" + String(p || "").replace(/^\/+/, "");
/** The Documentation button: the guide where it shows `page` (a tool, or `tools` for the start
 *  page), else the guide's home. */
const docsFor = (page) => { $("#docs-link").href = docs(Context.guidePage(page)); };
docsFor("tools");
if (root.dataset.admin) {
  $("#tools-admin").hidden = false;
}
// ---------- the signed-out page (enterprise#200) ----------
// After Sign out on a server that reads nothing without credentials, the app shows this page
// rather than load the page again: that would go through the sign-in, and a provider that
// still knows the browser would sign it in again at once. It holds no data and stays until
// the reader signs in again, which leads back to the page they signed out from.
const SIGNED_OUT = "signed-out";
const signedOutUrl = (back) => {
  const url = UI + "?" + SIGNED_OUT + "&return=" + enc(back);
  return window.ttUrl?.(url) ?? url;
};
const isSignedOut = () => new URLSearchParams(location.search).has(SIGNED_OUT);
/** The page signed out from: a path of this server, else the app's start. */
function signedOutReturn() {
  const back = new URLSearchParams(location.search).get("return") || "";
  // Parsed as the browser would follow it (which drops tabs and line breaks, so "/\t/x" is
  // "//x"): only an address on this page's own origin counts, and only its path is kept.
  let url;
  try { url = new URL(back, location.origin); } catch (e) { return UI; }
  return back.startsWith("/") && url.origin === location.origin ? url.pathname + url.search + url.hash : UI;
}
function signedOutPage() {
  const back = signedOutReturn();
  $("#signed-out-elsewhere").hidden = SignIn.leftProvider();
  $("#signed-out-actions").replaceChildren(
    ...sso.map((c) => el("a", { class: "btn primary", href: SignIn.loginUrl(c.login, back) }, "Sign in with " + c.name)),
    el("button", { class: "btn" + (sso.length ? "" : " primary"), type: "button", onclick: () => signIn("Sign in with an API key to read again.", { back, ask: true }) },
      sso.length ? "Sign in with a key" : "Sign in"));
  $("#signed-out-actions a, #signed-out-actions button")?.focus();
}

// Signed in with a key or with single sign-on, or not.
function signInButton() {
  const b = $("#tools-sign-in");
  b.hidden = EMBED;
  if (SignIn.key()) {
    b.textContent = "Sign out";
    b.title = "Forget the key and read anonymously";
    b.onclick = SignIn.signOut;
  } else if (session) {
    b.textContent = "Sign out";
    b.title = "End this browser's sign-in";
    b.onclick = () => SignIn.endSession(window.ttUrl?.(signOutUrl) ?? signOutUrl, anonymous ? null : signedOutUrl(here()));
  } else {
    b.textContent = "Sign in";
    b.title = sso.length ? "Sign in with your organisation's account, or with an API key" : "Read with an API key";
    b.onclick = () => signIn();
  }
}
signInButton();

// ---------- navigation ----------
/** Where a tool asks to go, as the admin UI's `page/ds?query`: a tool of the app here,
 *  another page (the admin UI's) by a full load. */
function go(where, replace) {
  const [p, q] = String(where).split("?");
  const [page, ds] = p.split("/").filter(Boolean);
  let url = ctx.link(page, ds ? decodeURIComponent(ds) : null, q);
  if (!url) return;
  if (!TOOLS.includes(page) && url !== UI) {
    // Another page (the admin UI's) is not for a frame: it opens in a tab of its own.
    if (EMBED) window.open(url, "_blank", "noopener"); else location.assign(url);
    return;
  }
  if (url !== path() + location.search) history[replace ? "replaceState" : "pushState"](null, "", url);
  route();
}
document.addEventListener("click", (e) => {
  const a = e.target.closest("a[data-route]");
  if (!a || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey || e.button !== 0) return;
  const href = path(new URL(a.href, location.href).pathname);
  if (!href.startsWith(UI)) return;
  e.preventDefault();
  const url = new URL(a.href, location.href);
  history.pushState(null, "", href + url.search);
  route();
});
window.addEventListener("popstate", () => route());

const shared = {
  // The tools' own headers: the client hint and the key; no admin token, no "view as".
  ctx, listDatasets: async () => inScope(await listDatasets()), requestHeaders: (url) => (url != null && SignIn.ours(url) ? SignIn.headers() : {}), applyTheme, preferred, docs, api: scopedApi, el, toast, fail, go,
  // Every request of a tool to a dataset carries the dataset's profile (#1401).
  // One fetch for the tools' own requests to the server (#1431): the dataset's profile, the
  // client hint (`X-TripleTrail-Client: tools`, which the audit log names) and, signed in, the key.
  fetch: (url, opts = {}) => toolsFetch(url, { ...opts, headers: { ...(SignIn.ours(String(url)) ? SignIn.headers() : {}), ...(opts.headers || {}) } }),
  profiled,
  copyText: Kit.copyText, copyButton: Kit.copyButton, withCopy: Kit.withCopy, store,
  // No admin token and no "view as" in the tools app.
  viewAs: { get: () => null, headers: SignIn.headers }, TOKEN_KEY: null,
  ApiError: Kit.ApiError, fmtNum: Kit.fmtNum, fmtBytes: Kit.fmtBytes, fmtTime: Kit.fmtTime,
};

// ---------- the header: the tools of the dataset shown, and the dataset picker ----------
function header(ds, tool) {
  const names = inScope(datasets || []).map((d) => d.name);
  const box = $("#tools-ds-box");
  // A dataset's own app (#1376): its name as plain text, no picker.
  box.hidden = !names.length || !!home;
  const own = $("#tools-ds-name");
  own.hidden = !home;
  own.textContent = home || "";
  homeLinks();
  const select = $("#tools-ds");
  const shown = ds || preferred(names);
  select.replaceChildren(...names.map((n) => el("option", { value: n, selected: n === shown }, n)));
  for (const a of $$("#tools-tabs a")) {
    const t = a.dataset.tool;
    a.hidden = !!shown && !has(shown, t);
    a.href = shown ? ctx.link(t, shown) : UI;
    if (t === tool) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current");
    if (shown) a.removeAttribute("aria-disabled"); else a.setAttribute("aria-disabled", "true");
  }
  Kit.showCurrentTab($("#tools-tabs"));
}
// The tabs' widths change once the page's font is there.
document.fonts?.ready.then(() => Kit.showCurrentTab($("#tools-tabs")));
$("#tools-ds").addEventListener("change", (e) => {
  const tool = document.body.dataset.page;
  store.set(DS_KEY, e.target.value);
  const next = e.target.value;
  // The same tool on the other dataset, or its first.
  const tool2 = has(next, tool) ? tool : TOOLS.find((t) => has(next, t));
  if (TOOLS.includes(tool) && tool2) go(tool2 + "/" + enc(next));
  else header(e.target.value, null);
});

// ---------- the start page ----------
let asked = 0;
async function find(ds, q) {
  const n = ++asked;
  const list = $("#start-results"), status = $("#start-status");
  list.replaceChildren();
  if (!q.trim()) { status.textContent = ""; return; }
  status.textContent = "Searching…";
  try {
    const r = await api("GET", "/" + enc(ds) + "/search/labels", { params: { q } });
    if (n !== asked) return;
    const results = r.results || [];
    status.textContent = results.length ? `${results.length} found in ${ds}` : `Nothing found in ${ds}`;
    list.replaceChildren(...results.map((x) => el("li", {},
      has(ds, "describe")
        ? el("a", { href: ctx.link("describe", ds, "iri=" + enc(x.iri)), "data-route": "", title: x.iri }, x.label || x.iri)
        : el("span", { title: x.iri }, x.label || x.iri),
      el("span", { class: "muted small" }, " ", x.classTitle || x.class || ""),
      el("span", { class: "tools-cross small" },
        has(ds, "explore") ? el("a", { href: ctx.link("explore", ds, "iri=" + enc(x.iri)), "data-route": "" }, "Explore") : null,
        has(ds, "map") ? el("a", { href: ctx.link("map", ds, "feature=" + enc(x.iri)), "data-route": "" }, "Map") : null))));
  } catch (e) {
    if (n !== asked) return;
    status.textContent = "The search failed: " + e.message;
  }
}
function startPage() {
  const names = inScope(datasets).map((d) => d.name);
  $("#start-empty").hidden = names.length > 0;
  $("#start-form").hidden = !names.length;
  const select = $("#start-ds");
  const shown = preferred(names);
  select.replaceChildren(...names.map((n) => el("option", { value: n, selected: n === shown }, n)));
  if (names.length) $("#start-q").focus();
}
$("#start-form").addEventListener("submit", (e) => {
  e.preventDefault();
  store.set(DS_KEY, $("#start-ds").value);
  find($("#start-ds").value, $("#start-q").value);
});
$("#start-ds").addEventListener("change", (e) => {
  store.set(DS_KEY, e.target.value);
  header(e.target.value, null);
  if ($("#start-q").value.trim()) find(e.target.value, $("#start-q").value);
});

// ---------- the describe tool: the server's describe page of the resource ----------
function crossLinks(ds, iri) {
  const nav = $("#describe-cross");
  nav.hidden = !iri;
  if (!iri) { nav.replaceChildren(); return; }
  nav.replaceChildren(
    el("span", { class: "muted small" }, "Open in"),
    has(ds, "explore") ? el("a", { class: "btn small", href: ctx.link("explore", ds, "iri=" + enc(iri)), "data-route": "" }, "Explore") : null,
    has(ds, "map") ? el("a", { class: "btn small", href: ctx.link("map", ds, "feature=" + enc(iri)), "data-route": "" }, "Map") : null,
    // A DESCRIBE query only of an IRI that can stand between < and > as it is.
    has(ds, "query") && /^[a-z][a-z0-9+.-]*:[^\s<>"{}|^`\\]*$/i.test(iri) ? el("button", { class: "btn small", type: "button", onclick: () => {
      try { sessionStorage.setItem("tripletrail-open-query", `DESCRIBE <${iri}>`); } catch (e) { /* storage off */ }
      go("query/" + enc(ds));
    } }, "Query") : null);
}
function describe(ds, iri = new URLSearchParams(location.search).get("iri") || "") {
  $("#describe-iri").value = iri;
  crossLinks(ds, iri);
  const frame = $("#describe-frame");
  frame.hidden = !iri;
  const src = profiled("/" + enc(ds) + "/describe?iri=" + enc(iri));
  if (!iri) frame.removeAttribute("src");
  else if (frame.dataset.src !== src) {
    frame.dataset.src = src;
    // The description is asked for by the app, with its headers (the client hint, #1431, and
    // signed in the key, #44), and shown from that answer. A frame's own request carries neither,
    // so a static bundle's server of another origin (#47) is the only one the frame asks itself.
    const url = window.ttUrl?.(src) ?? src;
    if (SignIn.key() || new URL(url, location.href).origin === location.origin) signedFrame(frame, url);
    else frame.src = url;
  }
  if (!iri) $("#describe-iri").focus();
}
/**
 * The description asked for with the app's headers (a frame's own request cannot carry them)
 * and shown from that answer; its links to other descriptions open in the tool (#44, #1431).
 */
let frameRun = 0;
async function signedFrame(frame, url) {
  const n = ++frameRun;
  frame.removeAttribute("src");
  try {
    const r = await fetch(url, { headers: { Accept: "text/html", ...SignIn.headers() } });
    if (n !== frameRun) return;
    if (r.status === 401) { unauthorized(); return; }
    const html = await r.text();
    const base = `<base href="${new URL(window.ttUrl?.(url) ?? url, location.href).href.replace(/"/g, "&quot;")}">`;
    frame.srcdoc = /<head[^>]*>/i.test(html) ? html.replace(/<head[^>]*>/i, (h) => h + base) : base + html;
  } catch (e) {
    if (n === frameRun) fail(e);
  }
}
$("#describe-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const ds = shownDataset;
  go("describe/" + enc(ds) + "?iri=" + enc($("#describe-iri").value.trim()));
});
// A link to another description, from a frame shown from the app's answer (describe.js, #1431).
window.addEventListener("message", (e) => {
  const frame = $("#describe-frame");
  if (e.origin !== location.origin || e.source !== frame.contentWindow || !e.data || typeof e.data.describe !== "string") return;
  const to = new URL(e.data.describe, location.href);
  const iri = to.searchParams.get("iri");
  if (shownDataset && iri && path(to.pathname) === "/" + enc(shownDataset) + "/describe") {
    go("describe/" + enc(shownDataset) + "?iri=" + enc(iri));
  } else {
    frame.removeAttribute("srcdoc");
    frame.src = to.href;
  }
});
// A link followed in the description opens another resource: the address and the links follow.
$("#describe-frame").addEventListener("load", (e) => {
  let loc;
  // A page of another origin (a static bundle's server, #47) keeps its address to itself.
  try { loc = new URL(e.target.contentWindow.location.href); } catch (err) { return; }
  // A link to another site opens in a new tab, not in the frame.
  try {
    e.target.contentDocument.addEventListener("click", (c) => {
      const a = c.target.closest && c.target.closest("a[href]");
      if (!a) return;
      const to = new URL(a.href, loc.href);
      if (to.origin !== location.origin) { a.target = "_blank"; a.rel = "noopener"; return; }
      // A frame that shows an answer (srcdoc) is not a page it can follow links from.
      const iri = to.searchParams.get("iri");
      if ($("#describe-frame").hasAttribute("srcdoc") && shownDataset && iri && path(to.pathname) === "/" + enc(shownDataset) + "/describe" && !c.defaultPrevented) {
        c.preventDefault();
        go("describe/" + enc(shownDataset) + "?iri=" + enc(iri));
        return;
      }
      // A resource's own IRI (#43) or a page of the app opens in the whole window: embedded
      // (#47), the app's own window, never the site that frames it, and it stays embedded.
      if (!/\/describe$/.test(path(to.pathname)) && !a.target) {
        if (EMBED) { a.href = new URL(embedded(to.href), to).href; a.target = "_parent"; } else a.target = "_top";
      }
    });
  } catch (err) { /* not this site's page */ }
  if (!loc || !shownDataset) return;
  if (path(loc.pathname) !== "/" + enc(shownDataset) + "/describe") return;
  const iri = new URLSearchParams(loc.search).get("iri");
  if (!iri || iri === shownIri()) return;
  e.target.dataset.src = path(loc.pathname) + loc.search;
  history.replaceState(null, "", ctx.link("describe", shownDataset, "iri=" + enc(iri)));
  $("#describe-iri").value = iri;
  crossLinks(shownDataset, iri);
});

// ---------- routing ----------
let shownDataset = null;
// A resource's own IRI, opened in a browser, answers with this page (#43): the describe tool
// of that resource, while the address stays the IRI.
const IN_PLACE = root.dataset.describeIri
  ? { ds: root.dataset.describeDataset, iri: root.dataset.describeIri, at: location.pathname + location.search }
  : null;
const inPlace = () => IN_PLACE && location.pathname + location.search === IN_PLACE.at ? IN_PLACE : null;
/** The resource the describe tool shows now. */
const shownIri = () => inPlace()?.iri ?? new URLSearchParams(location.search).get("iri");
function show(page) {
  document.body.dataset.page = page;
  for (const s of $$(".page")) s.hidden = s.id !== "page-" + page;
}
async function route() {
  const here = inPlace();
  const [ds, tool] = here
    ? [here.ds, "describe"]
    : path().slice(UI.length).split("/").filter(Boolean).map(decodeURIComponent);
  const signedOut = !ds && isSignedOut();
  if (datasets == null) {
    try { await listDatasets(); } catch (e) { datasets = []; fail(e); }
    // Signed in again (with a key, or a browser sign-in that came back here): back to the
    // page signed out from. Else the signed-out page asks for nothing by itself.
    if (signedOut && (SignIn.key() || session)) { location.replace(signedOutReturn()); return; }
    // The config answers without credentials (#1335), so it never asks for a key itself (#44):
    // a key it did not accept, or nothing to read without one, asks here.
    if (signedOut) { /* stays signed out */ } else if (SignIn.key() && !signedIn) unauthorized();
    else if (!SignIn.key() && !datasets.length && !EMBED) signIn("There is nothing here to read without a key: sign in to read more.");
  }
  home = ds && isAlone(ds) ? ds : null;
  const site = root.dataset.siteName || "TripleTrail";
  // The server answered "not found or not for you": the page says no more than that.
  // A page load carries no key (#44): signed in with one, the app's own list of what it may
  // read decides, and a dataset alone opens its search, as the server would have sent it.
  const withKey = !!SignIn.key();
  if (withKey && ds && !tool && datasets.some((d) => d.name === ds)) {
    const first = TOOLS.find((t) => has(ds, t));
    if (first) { go(first + "/" + enc(ds), true); return; }
  }
  const missing = (root.hasAttribute("data-missing") && !(withKey && ds && TOOLS.includes(tool))) ||
    (ds && !(TOOLS.includes(tool) && has(ds, tool)));
  root.removeAttribute("data-missing");
  if (tool !== "map") MapTool.leave();
  if (tool !== "explore") Explore.leave();
  if (tool !== "api") Api.leave();
  if (missing) {
    shownDataset = null;
    header(home, null);
    show("missing");
    docsFor("tools");
    document.title = "Not found · " + site;
    return;
  }
  if (signedOut) {
    shownDataset = null;
    header(null, null);
    show("signed-out");
    document.title = "Signed out · " + site;
    signedOutPage();
    return;
  }
  if (!ds) {
    shownDataset = null;
    header(null, null);
    show("start");
    docsFor("tools");
    document.title = site;
    startPage();
    return;
  }
  shownDataset = ds;
  // The dataset last opened, for the shared app: a dataset's own app names it in its link.
  if (!home) store.set(DS_KEY, ds);
  header(ds, tool);
  show(tool);
  docsFor(tool);
  document.title = `${TITLES[tool]} · ${ds} · ${site}`;
  const args = [enc(ds)];
  if (tool === "query") Query.render(shared, ds);
  else if (tool === "map") MapTool.render(shared, args);
  else if (tool === "search") Search.render(shared, args);
  else if (tool === "explore") Explore.render(shared, args);
  else if (tool === "api") Api.render(shared, args);
  else if (tool === "graphql") GraphQL.render(shared, args);
  else describe(ds, here ? here.iri : undefined);
}

// A resource's IRI that still opens in a description's frame opens in the whole window.
let framed = false;
if (IN_PLACE && window.top !== window) {
  try {
    if (window.top.location.origin === location.origin) { framed = true; window.top.location.replace(location.href); }
  } catch (e) { /* framed by another site: stay */ }
}
if (!framed) {
  applyTheme();
  route();
}

export { route };
