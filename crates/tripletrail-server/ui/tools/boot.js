// The static tools bundle (#47): the tools app served by any web server, against a TripleTrail
// server elsewhere. It takes the place of base.js, and its page loads it first. The app's
// scripts ask for the paths they ask for on the server: its own pages under `/~/`, and the
// data at the server's root (`/{ds}/sparql`, `/~/config.json`). This file sends each where it
// is: the pages, the files and the brand to the bundle (under BASE, the path it is served
// under), and the rest to the server that `config.json` beside it names (`endpoint`). It
// marks the page with what it knows (`window.TT_BUNDLE`), so the app can check that the
// server speaks the same tools API.
(() => {
  // The generator writes the bundle's path (`tripletrail tools-bundle --base-path`).
  const BASE = "";
  const TOOLS_API = 0;
  const VERSION = "";
  window.TT_BASE = "";
  let endpoint = null;
  /** The server: config.json's `endpoint` without its trailing slash ("" is this site). */
  const server = () => endpoint ?? "";
  const bundle = { version: VERSION, toolsApi: TOOLS_API, endpoint: null };
  window.TT_BUNDLE = bundle;
  const ready = fetch(BASE + "/config.json", { cache: "no-cache" })
    .then((r) => (r.ok ? r.json() : Promise.reject(new Error("config.json: " + r.status))))
    .then((c) => { endpoint = String(c.endpoint || "").replace(/\/+$/, ""); })
    .catch((e) => { endpoint = ""; bundle.error = String(e.message || e); })
    .then(() => {
      bundle.endpoint = server() || location.origin;
      bundle.origin = new URL(bundle.endpoint, location.href).origin;
    });
  bundle.ready = ready;
  /** The server's origin, to which the app sends a key. */
  window.ttServerOrigin = () => bundle.origin || location.origin;

  const own = (path) => path === BASE + "/" || path.startsWith(BASE + "/assets/") || path.startsWith(BASE + "/brand/");
  /** Where a root path of the app goes: `/~/config.json` and data to the server, the app's
   *  pages to the bundle. With `whole`, a whole URL of this site counts as its path. */
  const under = (url, whole) => {
    if (typeof url !== "string") return url;
    let path = url;
    if (url.startsWith(location.origin + "/")) {
      if (!whole) return url;
      path = url.slice(location.origin.length);
    } else if (!url.startsWith("/") || url.startsWith("//")) {
      return url;
    }
    if (/^\/~\/config\.json(?:[?#]|$)/.test(path)) return server() + path;
    if (/^\/~(?:[/?#]|$)/.test(path)) return BASE + (path.startsWith("/~/") ? path.slice(2) : "/" + path.slice(2));
    if (own(path)) return url;
    return server() + path;
  };
  /** The path of this page as the app knows it, under `/~/`. */
  window.ttPath = (path = location.pathname) =>
    path === BASE || path.startsWith(BASE + "/") ? "/~/" + path.slice(BASE.length + 1) : path;
  window.ttUrl = (url) => under(url instanceof URL ? url.href : url, true);

  const fetchNative = window.fetch;
  window.fetch = async function (input, init) {
    if (!(typeof input === "string" && own(input))) await ready;
    if (typeof input === "string") input = under(input, true);
    else if (input instanceof URL) input = under(input.href, true);
    else if (input instanceof Request && under(input.url, true) !== input.url) input = new Request(under(input.url, true), input);
    return fetchNative.call(this, input, init);
  };
  const open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    return open.call(this, method, under(url instanceof URL ? url.href : url, true), ...rest);
  };
  if (window.EventSource) {
    const Source = window.EventSource;
    window.EventSource = class extends Source {
      constructor(url, options) {
        super(under(url instanceof URL ? url.href : url, true), options);
      }
    };
  }
  // The address bar shows the bundle's paths; the app writes its own (`/~/…`).
  for (const name of ["pushState", "replaceState"]) {
    const original = history[name];
    history[name] = function (state, title, url) {
      const u = url instanceof URL ? url.href : url;
      return original.call(this, state, title, typeof u === "string" && /^\/~(?:[/?#]|$)/.test(u) ? under(u, false) : u);
    };
  }
  const windowOpen = window.open;
  window.open = function (url, ...rest) {
    return windowOpen.call(this, url == null ? url : under(url instanceof URL ? url.href : url, false), ...rest);
  };
  // The links, images, frames and forms the scripts add: the app's to the bundle, the data's
  // (a describe page, a download) to the server.
  const ATTRIBUTES = ["href", "src", "action"];
  const fix = (element) => {
    for (const name of ATTRIBUTES) {
      const value = element.getAttribute?.(name);
      if (value != null) {
        const fixed = under(value, false);
        if (fixed !== value) element.setAttribute(name, fixed);
      }
    }
  };
  const fixAll = (root) => {
    if (root.nodeType !== 1) return;
    fix(root);
    for (const e of root.querySelectorAll("[href],[src],[action]")) fix(e);
  };
  new MutationObserver((changes) => {
    for (const c of changes) {
      if (c.type === "attributes") fix(c.target);
      else for (const n of c.addedNodes) fixAll(n);
    }
  }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ATTRIBUTES });
  document.addEventListener("click", (e) => {
    const a = e.target instanceof Element && e.target.closest("a[href]");
    if (a) fix(a);
  }, true);
})();
