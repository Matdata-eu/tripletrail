// What every page of the web UI shares (#41): storage that survives blocked site data, number
// and time formats, elements, toasts, copy buttons and the API client. Taken out of app.js
// as it was; the tools get these through the `ui` the shell gives them. An ES module;
// the admin pages read it as `window.TripleTrailKit` (admin/modules.js).

import { t } from "./text.js";

const $ = (sel, root = document) => root.querySelector(sel);

// ---------- storage (may be unavailable: private windows, blocked site data) ----------
const store = {
  get(k) { try { return localStorage.getItem(k); } catch (e) { return null; } },
  set(k, v) { try { v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch (e) { /* ignore */ } },
};

// ---------- formatting ----------
const nf = new Intl.NumberFormat();
const fmtNum = (n) => (n == null ? "–" : nf.format(n));
/** A size in steps of 1,024, with their own unit names (KiB, not KB, #1817). */
function fmtBytes(n) {
  if (n == null) return "–";
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return (i ? n.toFixed(n < 10 ? 1 : 0) : n) + " " + u[i];
}
function fmtTime(s) {
  if (!s) return "–";
  const d = new Date(s);
  return isNaN(d) ? s : d.toLocaleString();
}
/** A time (ms since 1970) as "5 min ago", "3 h ago", "2 days ago"; a date once older. */
function fmtAgo(ms) {
  const sec = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (sec < 60) return "just now";
  if (sec < 3600) return Math.round(sec / 60) + " min ago";
  if (sec < 86400) return Math.round(sec / 3600) + " h ago";
  if (sec < 30 * 86400) return Math.round(sec / 86400) + " days ago";
  return new Date(ms).toLocaleDateString();
}
function fmtDuration(sec) {
  if (sec == null) return "–";
  const d = Math.floor(sec / 86400), h = Math.floor(sec / 3600) % 24, m = Math.floor(sec / 60) % 60;
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : m ? `${m}m ${sec % 60}s` : `${sec}s`;
}
function el(tag, attrs = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") e.className = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) if (c != null) e.append(c.nodeType ? c : String(c));
  return e;
}
function toast(message, kind = "") {
  const t = el("div", { class: "toast " + kind, role: kind === "bad" ? "alert" : "status" }, message);
  $("#toasts").append(t);
  setTimeout(() => t.remove(), kind === "bad" ? 8000 : 4000);
}

// ---------- copy and share ----------
/** Puts `text` on the clipboard, and says so: `what` names it ("IRI", "Link"). Pages served
 *  over plain HTTP (not localhost) have no Clipboard API: a hidden text area does it there. */
async function copyText(text, what = "Text") {
  let done = false;
  try {
    if (navigator.clipboard && window.isSecureContext) { await navigator.clipboard.writeText(text); done = true; }
  } catch (e) { /* the fallback below */ }
  if (!done) {
    const area = el("textarea", { readonly: true, "aria-hidden": "true", style: "position:fixed;top:0;left:0;opacity:0;pointer-events:none" });
    area.value = text;
    document.body.append(area);
    area.select();
    try { done = document.execCommand("copy"); } catch (e) { done = false; }
    area.remove();
  }
  if (done) toast(what + " copied");
  else prompt("Copy the " + what.toLowerCase() + ":", text);
  return done;
}
const COPY_ICON = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
const DONE_ICON = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5 10 17l9-10"/></svg>';
/** A small button that copies `text` (an IRI, by default) to the clipboard. */
function copyButton(text, what = "IRI") {
  const b = el("button", { type: "button", class: "copy-btn", title: "Copy the " + what.toLowerCase() + ": " + text, "aria-label": "Copy the " + what.toLowerCase() });
  b.innerHTML = COPY_ICON;
  b.addEventListener("click", async (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (await copyText(text, what)) {
      b.innerHTML = DONE_ICON;
      b.classList.add("done");
      setTimeout(() => { b.innerHTML = COPY_ICON; b.classList.remove("done"); }, 1500);
    }
  });
  return b;
}
/** `text` (an IRI, an endpoint) followed by its copy button. */
const withCopy = (text, what) => el("span", { class: "with-copy" }, el("span", { class: "mono" }, text), copyButton(text, what));

// ---------- API ----------
class ApiError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}
/** An API client: `api(method, path, {params, form, body, type, headers, signal})` gives the answer's
 *  JSON (or text), or throws an ApiError. `headers()` adds the caller's (a token);
 *  `unauthorized()` is told of a 401 before the error is thrown. */
const client = ({ headers: extra = () => ({}), unauthorized = () => {} } = {}) => async function api(method, path, { params, form, body, type, headers: own, signal } = {}) {
  const url = new URL(path, location.origin);
  if (params) for (const [k, v] of Object.entries(params)) if (v != null && v !== "") url.searchParams.set(k, v);
  // The UI's own requests: a workspace's history leaves them out.
  const headers = { "X-TripleTrail-Client": "ui", ...own, ...extra() };
  let payload = body;
  if (form) { payload = new URLSearchParams(form); headers["Content-Type"] = "application/x-www-form-urlencoded"; }
  if (type) headers["Content-Type"] = type;
  const r = await fetch(url, { method, headers, body: payload, signal });
  const text = await r.text();
  if (!r.ok) {
    if (r.status === 401) unauthorized();
    throw new ApiError(r.status, text.trim() || r.statusText);
  }
  try { return parseJson(text); } catch (e) { return text; }
};

// ---------- a write refused for the shapes (#1662) ----------
/** The end of an IRI, for a table; other text as it is. */
function localName(iri) {
  const end = /^[a-z][a-z0-9+.-]*:\S+$/i.test(iri) ? iri.replace(/[#/]+$/, "").split(/[#/]/).pop() : iri;
  try { return decodeURIComponent(end) || iri; } catch (e) { return end || iri; }
}
/** The violations that a write would have added, when `answer` (its problem document, or the
 *  text of it) says that the dataset refused it for its shapes; else null. SPARQL's and the
 *  REST API's answers both: `{count, list: [{node, path, value, message, shape}]}`, where
 *  `node`, `path` and `value` are null when the answer leaves them out. */
function refusal(answer) {
  let p = answer;
  if (typeof p === "string") { try { p = JSON.parse(p); } catch (e) { return null; } }
  if (!p || p.status !== 422 || typeof p.resultCount !== "number" || !Array.isArray(p.errors)) return null;
  const text = (v) => (v == null ? null
    : typeof v !== "object" ? String(v)
    : v.type === "bnode" ? t("refused.unnamed")
    : v.value != null ? String(v.value) : v.id || JSON.stringify(v));
  return {
    count: p.resultCount,
    list: p.errors.map((e) => {
      const shape = e.shape || e.shapeIri || "";
      return {
        node: text(e.judgedNode || e.focusNode),
        path: e.key || (e.resultPath ? e.resultPath.replace(/^<([^<>]*)>$/, "$1") : null),
        value: text(e.value),
        message: e.message || (e.messages || [])[0] || t("refused.fails", { shape: localName(shape) }),
        shape,
      };
    }),
  };
}
/** That, as a table that a screen reader announces. */
function refusalBox(r) {
  const cell = (text, none) => el("td", text == null ? { class: "muted" } : { title: text }, text == null ? none : localName(text));
  return el("div", { class: "refused", role: "alert" },
    el("p", {}, r.count === 1 ? t("refused.one") : t("refused.many", { n: fmtNum(r.count) })),
    r.list.length ? el("div", { class: "table-wrap" }, el("table", { class: "grid small" },
      el("thead", {}, el("tr", {}, [t("refused.resource"), t("refused.property"), t("refused.value"), t("refused.wrong")].map((h) => el("th", { scope: "col" }, h)))),
      el("tbody", {}, r.list.map((x) => el("tr", {}, cell(x.node, t("refused.hidden")), cell(x.path, ""), cell(x.value, ""),
        el("td", { title: x.shape }, x.message)))))) : null,
    r.count > r.list.length ? el("p", { class: "muted small" }, t("refused.first", { shown: r.list.length, n: fmtNum(r.count) })) : null);
}

// ---------- a dataset's shapes profile (#1401) ----------
/** The readers that take a shapes profile (#1367): Search, Describe and the Map's tiles and
 *  OGC API. Other services of a dataset (`sparql`, `query`, `update`, `data`...) get none. */
const PROFILED = new Set(["search", "describe", "tiles", "ogc"]);
/** `url` with `profile=` when it asks one of this page's server's readers (`PROFILED`) about a
 *  dataset that `profileOf(name)` gives a shapes profile, and does not name one itself; else
 *  `url` as it is. `base` is the path of `serve --base-path` (#588), which an absolute URL has
 *  in front of the dataset. Paths under `/~/` and `/$/` belong to no dataset. */
function profiled(url, profileOf, base = "") {
  if (!profileOf || url == null) return url;
  let u;
  try { u = new URL(String(url), location.href); } catch (e) { return url; }
  const prefix = serverPath(u, base);
  if (prefix == null || u.searchParams.has("profile")) return url;
  // The bundle's server: only its own paths, under its endpoint's.
  if (u.origin !== location.origin && prefix && !u.pathname.startsWith(prefix + "/")) return url;
  let path = u.pathname;
  if (prefix && path.startsWith(prefix + "/")) path = path.slice(prefix.length);
  const [, first = "", service = ""] = path.split("/");
  let ds = "";
  try { ds = decodeURIComponent(first); } catch (e) { return url; }
  const profile = ds && ds !== "~" && ds !== "$" && PROFILED.has(service) ? profileOf(ds) : null;
  if (!profile) return url;
  u.searchParams.set("profile", profile);
  // A path stays a path: the page's own requests keep their form.
  return String(url).startsWith("/") ? u.pathname + u.search + u.hash : u.href;
}
/** The path in front of the datasets when `u` is this page's server, else null: `base` on the
 *  page's own origin, and the endpoint's path on the server a static bundle of the tools reads
 *  from (`TT_BUNDLE`, #47), whose answers (a style's tiles) name that server's origin. */
function serverPath(u, base) {
  if (u.origin === location.origin) return base;
  const endpoint = globalThis.TT_BUNDLE?.endpoint;
  if (!endpoint) return null;
  let server;
  try { server = new URL(endpoint, location.href); } catch (e) { return null; }
  return u.origin === server.origin ? server.pathname.replace(/\/+$/, "") : null;
}
/** `fetch` for the tools: every request to a dataset carries its profile (#1401). */
const fetcher = (profileOf, base = "") => (url, opts) => fetch(profiled(url, profileOf, base), opts);

/** Scrolls a row of tabs that is wider than the window (a phone's) to its current tab, when
 *  that is not wholly in view (#1583): the row alone, at once. */
function showCurrentTab(nav) {
  const tab = nav?.querySelector(':scope > a[aria-current="page"]');
  if (!tab || nav.scrollWidth <= nav.clientWidth) return;
  const n = nav.getBoundingClientRect(), t = tab.getBoundingClientRect();
  if (t.left >= n.left && t.right <= n.right) return;
  // In the middle, so that the tabs on both sides say that there are more.
  nav.scrollLeft += t.left - n.left - (n.width - t.width) / 2;
}

/** Tabulator's grid in `holder`, once built, for a screen reader (#1820): its rows are in the
 *  row groups a grid needs. As Tabulator makes them, the header is a group in a group, and the
 *  body's group is inside a scroll box without a role. */
function gridRoles(holder) {
  holder.querySelector(".tabulator-header-contents")?.setAttribute("role", "presentation");
  holder.querySelector(".tabulator-tableholder")?.setAttribute("role", "rowgroup");
  holder.querySelector(".tabulator-table")?.setAttribute("role", "presentation");
  // A grid holds rows only: the footer's page buttons are in a cell of a row.
  const pages = holder.querySelector(".tabulator-paginator");
  if (pages) {
    pages.setAttribute("role", "gridcell");
    pages.closest(".tabulator-footer-contents")?.setAttribute("role", "row");
    pages.closest(".tabulator-footer")?.setAttribute("role", "rowgroup");
  }
}

/** The page's "Skip to the content" link: the focus goes to `<main>`, without the link's `#main`
 *  in the address, whose hash the Query and Map pages use for what they show. */
function skipLink() {
  document.querySelector(".skip-link")?.addEventListener("click", (e) => {
    e.preventDefault();
    const main = document.getElementById("main");
    main.tabIndex = -1;
    main.focus();
  });
}

/** A number typed with a decimal comma, with a point (#2226): "22,5" is 22.5, as the CSV import
 *  reads it. Other text is left as it is, "1.234,5" too. */
const pointed = (text) => String(text ?? "").trim().replace(/^([-+]?\d+),(\d+)$/, "$1.$2");

/** Why classes of `/search/classes` have no records on a page of dataset `ds`: they are only in
 *  named graphs, which the pages do not read (#2209). Null when none of `classes` is so. */
function elsewhere(classes, ds) {
  const away = classes.filter((c) => c.graphs && c.graphs.length);
  if (!away.length) return null;
  const graphs = [...new Set(away.flatMap((c) => c.graphs))];
  const of = away.length === 1 ? away[0].title : away.length === 2 ? `${away[0].title} and ${away[1].title}` : `${away.length} classes`;
  return `The records of ${of} are in the named graph${graphs.length === 1 ? "" : "s"} ${graphs.slice(0, 3).join(", ")}, and this page shows the default graph. `
    + `To see them here, add them to it with the update ADD <${graphs[0]}> TO DEFAULT, or start the server with --union-default-graph ${ds}.`;
}

/** Whether `text` is a number as a person types it, with a decimal comma too. */
const isNumber = (text) => /^[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?$/i.test(pointed(text));

/** The digits and the power of ten of a number's text: the same for the same number. */
function digitsOf(text) {
  const [, sign, whole, fraction = "", e = "0"] = /^([-+]?)(\d*)\.?(\d*)(?:e([-+]?\d+))?$/i.exec(text) || [, "", text];
  const digits = (whole + fraction).replace(/^0+/, "");
  const kept = digits.replace(/0+$/, "");
  return kept ? (sign === "-" ? "-" : "") + kept + "e" + (Number(e) - fraction.length + digits.length - kept.length) : "0";
}

/** The number `text` is, or `text` itself when a number of the browser has not all its digits
 *  (#2270): an 18-digit serial number stays as it is stored. The REST API takes such a text. */
function exactNumber(text) {
  const n = Number(text);
  return Number.isNaN(n) || (/\d(?:\.?\d){15}/.test(text) && digitsOf(text) !== digitsOf(String(n))) ? text : n;
}

/** `JSON.parse`, with the numbers that the browser would round given as text (`exactNumber`);
 *  a GeoJSON geometry keeps numbers. */
function parseJson(text) {
  if (!/\d(?:\.?\d){15}/.test(text)) return JSON.parse(text);
  const exact = text.replace(/"[^"\\]*(?:\\.[^"\\]*)*"|-?\d[\d.]{15,}(?:e[-+]?\d+)?/gi, (t) =>
    (t[0] === '"' || typeof exactNumber(t) === "number" ? t : '"' + t + '"'));
  const numbers = (v) => (Array.isArray(v) ? v.map(numbers) : typeof v === "string" ? Number(v) : v);
  return JSON.parse(exact, (k, v) => ((k === "coordinates" || k === "bbox") && Array.isArray(v) && v.length && !v.some((x) => typeof x === "string" && !isNumber(x)) ? numbers(v) : v));
}

export { elsewhere, isNumber, exactNumber, parseJson, pointed, skipLink, gridRoles, showCurrentTab, store, fmtNum, fmtBytes, fmtTime, fmtAgo, fmtDuration, el, toast, copyText, copyButton, withCopy, ApiError, client, refusal, refusalBox, profiled, fetcher };
