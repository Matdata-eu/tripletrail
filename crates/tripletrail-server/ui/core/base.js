// Behind a reverse proxy under a path (`serve --base-path /tt`, #588). The server writes the
// path into this line, and into the links and scripts of its pages. The scripts of the web UI
// still ask for root paths (`/$/ui/…`, `/{ds}/sparql`): this file, which every page loads
// first, puts the path in front of them where they leave the page: fetch, XMLHttpRequest,
// EventSource, the address bar (history), window.open, and the href, src and action of the
// elements the scripts add. Without a base path it changes nothing. It leaves `/cdn-cgi/`
// alone: a CDN in front (Cloudflare) answers that path at the root of the site, and its
// injected analytics beacon posts there (tripletrail-demo#41).
(() => {
  const BASE = "";
  window.TT_BASE = BASE;
  /** `path` with the base path in front when it is a root path of this server. */
  const under = (path) => {
    if (!BASE || typeof path !== "string") return path;
    if (path.startsWith("/") && !path.startsWith("//")) {
      if (path.startsWith("/cdn-cgi/")) return path;
      return path === BASE || path.startsWith(BASE + "/") || path.startsWith(BASE + "?") ? path : BASE + path;
    }
    // A whole URL on this origin that leaves the base path out.
    if (path.startsWith(location.origin + "/")) {
      return location.origin + under(path.slice(location.origin.length));
    }
    return path;
  };
  /** The path of this page without the base path, as the scripts know it. */
  window.ttPath = (path = location.pathname) => (BASE && path.startsWith(BASE + "/") ? path.slice(BASE.length) : path);
  window.ttUrl = under;
  if (!BASE) return;
  const fetch = window.fetch;
  window.fetch = function (input, init) {
    if (typeof input === "string") input = under(input);
    else if (input instanceof URL) input = under(input.href);
    else if (input instanceof Request && under(input.url) !== input.url) input = new Request(under(input.url), input);
    return fetch.call(this, input, init);
  };
  const open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    return open.call(this, method, under(url instanceof URL ? url.href : url), ...rest);
  };
  if (window.EventSource) {
    const Source = window.EventSource;
    window.EventSource = class extends Source {
      constructor(url, options) {
        super(under(url instanceof URL ? url.href : url), options);
      }
    };
  }
  for (const name of ["pushState", "replaceState"]) {
    const original = history[name];
    history[name] = function (state, title, url) {
      return original.call(this, state, title, url == null ? url : under(url instanceof URL ? url.href : url));
    };
  }
  const windowOpen = window.open;
  window.open = function (url, ...rest) {
    return windowOpen.call(this, url == null ? url : under(url instanceof URL ? url.href : url), ...rest);
  };
  // The elements the scripts add or change: their links, images and forms.
  const ATTRIBUTES = ["href", "src", "action"];
  const fix = (element) => {
    for (const name of ATTRIBUTES) {
      const value = element.getAttribute?.(name);
      if (value != null) {
        const fixed = under(value);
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
  // A click on a link the observer has not reached yet (added in the same task).
  document.addEventListener("click", (e) => {
    const a = e.target instanceof Element && e.target.closest("a[href]");
    if (a) fix(a);
  }, true);
})();
