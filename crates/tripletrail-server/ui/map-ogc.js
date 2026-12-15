// The Map page's OGC API panel (#1215): what the dataset's OGC API – Features endpoint is, its
// landing page URL to copy into QGIS or another GIS, the URL of each layer in view, the steps
// in QGIS, and whether the viewer may edit a layer there (Part 4). The URLs are the ones the
// server writes in its own answers (`links` of `/{ds}/ogc` and `/{ds}/ogc/collections`), so
// they carry the address and path prefix the server is reached by (--base-path, a proxy).
//
// map.js calls TripleTrailMapOgc.open({ ui, ds, shown }) from its "OGC API" button.
"use strict";

(function (root) {
  /** The `href` of the link of `rel` (and `type`, when given) among `links`, or null. */
  function linkOf(links, rel, type) {
    const all = (links || []).filter((l) => l && l.rel === rel && (!type || l.type === type));
    return all.length ? all[0].href : null;
  }

  /** A URL without its `f=` format parameter: what a GIS takes as the endpoint. */
  function bare(url) {
    if (!url) return url;
    try {
      const u = new URL(url, "http://x/");
      u.searchParams.delete("f");
      const out = /^[a-z]+:\/\//i.test(url) ? u.href : u.pathname + u.search + u.hash;
      return out.replace(/\?$/, "");
    } catch (e) { return url; }
  }

  /** Whether an `Allow` header lets the caller write the collection's features. */
  const writable = (allow) => /\b(POST|PUT|PATCH|DELETE)\b/i.test(allow || "");

  let dialog = null;

  /**
   * Opens the panel for dataset `ds`; `shown()` gives the collections on the map in view
   * (`{id, title}`). Everything is read with the viewer's token and view-as headers.
   */
  async function open({ ui, ds, shown }) {
    const el = ui.el;
    const enc = encodeURIComponent;
    const headers = () => {
      const h = { Accept: "application/json", ...ui.viewAs.headers() };
      const token = ui.store.get(ui.TOKEN_KEY);
      if (token) h.Authorization = "Bearer " + token;
      return h;
    };
    if (dialog) dialog.remove();
    const body = el("div", { class: "dlg-body map-ogc-body" }, el("p", { class: "muted" }, "Reading the OGC API…"));
    dialog = el("dialog", { class: "dlg map-ogc", id: "map-ogc", "aria-labelledby": "map-ogc-title" },
      el("div", { class: "dlg-head" }, el("h2", { id: "map-ogc-title" }, "Use this map in QGIS and other GIS tools"),
        el("button", { class: "icon-btn close", type: "button", "aria-label": "Close", onclick: () => dialog.close() }, "✕")),
      body);
    dialog.addEventListener("click", (e) => { if (e.target === dialog) dialog.close(); });
    document.body.append(dialog);
    dialog.showModal();

    let landing, collections;
    try {
      [landing, collections] = await Promise.all([
        ui.api("GET", "/" + enc(ds) + "/ogc", { params: { f: "json" } }),
        ui.api("GET", "/" + enc(ds) + "/ogc/collections", { params: { f: "json" } }),
      ]);
    } catch (e) {
      body.replaceChildren(el("p", { class: "error" }, "The OGC API could not be read: " + (e.message || e)));
      return;
    }
    const home = bare(linkOf(landing.links, "self")) || location.origin + "/" + enc(ds) + "/ogc";
    const browse = linkOf(collections.links, "alternate", "text/html") || "/" + enc(ds) + "/ogc/collections?f=html";
    const byId = new Map((collections.collections || []).map((c) => [c.id, c]));
    const inView = (shown() || []).filter((c) => byId.has(c.id));

    // Each layer in view: its URL, and whether this viewer may edit it from QGIS.
    const rows = inView.map((c) => {
      const url = bare(linkOf(byId.get(c.id).links, "self")) || home + "/collections/" + enc(c.id);
      const edit = el("span", { class: "muted small map-ogc-edit", "data-collection": c.id }, "…");
      return { c, url, edit, row: el("li", { class: "map-ogc-layer" },
        el("strong", {}, c.title || c.id), " ", edit, el("span", { class: "with-copy" }, el("code", { class: "map-ogc-url" }, url), ui.copyButton(url, "URL"))) };
    });
    const guide = (anchor) => ui.docs("guide/10-maps-and-apis#" + anchor);
    body.replaceChildren(
      el("p", {}, "This dataset is also served as ", el("strong", {}, "OGC API – Features"),
        ": a standard web API that QGIS, ArcGIS, GDAL, Leaflet and OpenLayers read without SPARQL. Each layer on this map is a collection there."),
      el("h3", {}, "The address to give your GIS"),
      el("p", { class: "with-copy map-ogc-home" }, el("code", { id: "map-ogc-url", class: "map-ogc-url" }, home), ui.copyButton(home, "URL")),
      el("h3", {}, "In QGIS"),
      el("ol", { class: "map-ogc-steps" },
        el("li", {}, "Layer → Add Layer → Add WFS / OGC API – Features Layer."),
        el("li", {}, "New connection: any name, the address above as its URL, and Version ", el("em", {}, "OGC API – Features"), "."),
        el("li", {}, "On a server with tokens: Authentication → a new ", el("em", {}, "API Header"), " configuration with the header ",
          el("code", {}, "Authorization"), " and the value ", el("code", {}, "Bearer"), " followed by your token."),
        el("li", {}, "Connect, pick a collection and Add.")),
      el("h3", {}, "Layers in view"),
      rows.length ? el("ul", { class: "map-ogc-layers" }, rows.map((r) => r.row))
        : el("p", { class: "muted small" }, "No layer is shown on the map right now: every collection is listed in the OGC API."),
      el("h3", {}, "Editing"),
      el("p", { class: "small" }, "A layer is editable in QGIS (3.32 or later, OGC API – Features Part 4) when you may write the dataset: toggle editing, " +
        "change features and save, and the changes go into the dataset. Otherwise QGIS opens it read-only. Next to each layer above it says which it is for you."),
      el("p", { class: "small" },
        el("a", { href: browse, target: "_blank", rel: "noopener", id: "map-ogc-browse" }, "Browse the collections"), " · ",
        el("a", { href: guide("ogc-api-features-data-for-gis-tools"), target: "_blank", rel: "noopener" }, "OGC API in the guide"), " · ",
        el("a", { href: guide("edit-a-layer-in-qgis"), target: "_blank", rel: "noopener" }, "Editing in QGIS")));

    // What QGIS will be told (`OPTIONS` answers the methods this caller may use).
    await Promise.all(rows.map(async (r) => {
      let allow = "";
      try {
        const res = await fetch("/" + enc(ds) + "/ogc/collections/" + enc(r.c.id) + "/items", { method: "OPTIONS", headers: headers() });
        allow = res.headers.get("Allow") || "";
      } catch (e) { /* unknown: said as read-only */ }
      r.edit.textContent = writable(allow) ? "(you may edit it)" : "(read-only for you)";
      r.edit.classList.toggle("ok", writable(allow));
    }));
  }

  const api = { open, linkOf, bare, writable };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailMapOgc = api;
})(typeof window !== "undefined" ? window : globalThis);
