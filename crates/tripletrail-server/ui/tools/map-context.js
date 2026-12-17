// The Map page's context menu (#1216): a right-click (a long press on touch) on the map opens a
// menu for that place: copy its coordinates (also in the EPSG code the Tools panel shows), what
// is here, measure from here, filter the layers to what lies near here, centre or zoom in here,
// and open the place in OpenStreetMap. Items that do not apply are left out. Shift+right-click
// keeps the browser's own menu. The menu closes on Esc, a click outside it, or a move of the map;
// arrow keys, Home and End move between its items.
//
// map.js calls TripleTrailMapContext.attach({ map, ui, tools, whatsHere, hasFeatures }).
"use strict";

(function (root) {
  /** How long a touch must rest, in ms, and how far it may wander, in px, to open the menu. */
  const LONG_PRESS = 550;
  const SLOP = 10;
  // After the release of a long press, how long (ms) a tap's events cannot close the menu.
  const QUIET = 600;

  /** A coordinate to 5 decimals (about a metre), as text. */
  const fix = (x) => (Math.round(x * 1e5) / 1e5).toFixed(5);

  /** The place [lon, lat] as "lat, lon", the way most map tools take it. */
  const latLon = (p) => fix(p[1]) + ", " + fix(p[0]);

  /** The place as WKT in CRS84 (longitude first). */
  const wkt = (p) => "POINT(" + fix(p[0]) + " " + fix(p[1]) + ")";

  /** OpenStreetMap at the place and zoom (whole zoom levels, 0 to 19). */
  const osmUrl = (p, zoom) => {
    const z = Math.max(0, Math.min(19, Math.round(zoom)));
    return `https://www.openstreetmap.org/?mlat=${fix(p[1])}&mlon=${fix(p[0])}#map=${z}/${fix(p[1])}/${fix(p[0])}`;
  };

  /**
   * The menu's items at place `p` ([lon, lat]) and screen point `point`: {label, run} each, or
   * a separator ("-"). `ctx` holds the map, ui, tools and the page's own actions.
   */
  function items(ctx, p, point) {
    const { map, ui, tools } = ctx;
    const out = [];
    out.push({ id: "copy", label: "Copy " + latLon(p), hint: "latitude, longitude", run: () => ui.copyText(latLon(p), "Coordinates") });
    out.push({ id: "copy-wkt", label: "Copy as WKT", hint: wkt(p), run: () => ui.copyText(wkt(p), "Point") });
    const epsg = tools && tools.epsg ? tools.epsg() : "";
    if (epsg) {
      out.push({ id: "copy-epsg", label: "Copy in EPSG:" + epsg, run: () =>
        tools.project(p).then((w) => ui.copyText(w, "Point")).catch((e) => ui.toast(e.message || String(e), "bad")) });
    }
    out.push("-");
    if (ctx.hasFeatures && ctx.hasFeatures(point)) out.push({ id: "here", label: "What's here?", run: () => ctx.whatsHere(point, p) });
    if (tools && tools.measureFrom) out.push({ id: "measure", label: "Measure from here", run: () => tools.measureFrom(p) });
    if (tools && tools.near) out.push({ id: "near", label: "Show only what lies near here", hint: "within " + tools.nearDistance() + " m", run: () => tools.near(p) });
    out.push("-");
    out.push({ id: "center", label: "Centre the map here", run: () => map.easeTo({ center: p }) });
    out.push({ id: "zoom", label: "Zoom in here", run: () => map.easeTo({ center: p, zoom: Math.min(map.getMaxZoom(), map.getZoom() + 2) }) });
    out.push({ id: "osm", label: "Open in OpenStreetMap", href: osmUrl(p, map.getZoom()) });
    // No separator first or last, and none twice.
    return out.filter((x, i, all) => x !== "-" || (i > 0 && i < all.length - 1 && all[i - 1] !== "-"));
  }

  function attach(ctx) {
    const { map, ui } = ctx;
    const el = (...a) => ui.el(...a);
    const container = map.getContainer();
    let menu = null;
    let back = null;

    function close() {
      if (!menu) return;
      menu.remove();
      menu = null;
      document.removeEventListener("mousedown", outside, true);
      document.removeEventListener("touchstart", outside, true);
      if (back && back.isConnected) back.focus({ preventScroll: true });
    }
    // After a long press the finger is still down, and on its release a phone may send the
    // touch and mouse events of a tap: none of them closes the menu that press opened.
    let pressing = false;
    let quietUntil = 0;
    function outside(e) {
      if (!menu || menu.contains(e.target)) return;
      if (pressing || performance.now() < quietUntil) return;
      close();
    }

    function open(point, lngLat) {
      close();
      const w = lngLat.wrap ? lngLat.wrap() : lngLat;
      const p = [w.lng, w.lat];
      back = document.activeElement;
      const entries = items(ctx, p, point).map((it) => {
        if (it === "-") return el("li", { role: "separator", class: "map-menu-sep" });
        const label = [el("span", {}, it.label), it.hint ? el("span", { class: "muted small" }, it.hint) : null];
        const item = it.href
          ? el("a", { role: "menuitem", class: "map-menu-item", tabindex: "-1", href: it.href, target: "_blank", rel: "noopener", "data-item": it.id, onclick: () => close() }, ...label)
          : el("button", { type: "button", role: "menuitem", class: "map-menu-item", tabindex: "-1", "data-item": it.id, onclick: () => { close(); it.run(); } }, ...label);
        return el("li", { role: "none" }, item);
      });
      menu = el("ul", { class: "map-menu card", id: "map-menu", role: "menu", "aria-label": "This place on the map", onkeydown: keys }, ...entries);
      container.append(menu);
      // Inside the map, flipped to the left or up when it would run over the edge.
      const r = container.getBoundingClientRect();
      const m = menu.getBoundingClientRect();
      const x = point.x + m.width > r.width ? Math.max(0, point.x - m.width) : point.x;
      const y = point.y + m.height > r.height ? Math.max(0, point.y - m.height) : point.y;
      menu.style.left = x + "px";
      menu.style.top = y + "px";
      document.addEventListener("mousedown", outside, true);
      document.addEventListener("touchstart", outside, true);
      const first = menu.querySelector(".map-menu-item");
      if (first) first.focus({ preventScroll: true });
    }

    function keys(e) {
      const all = [...menu.querySelectorAll(".map-menu-item")];
      const i = all.indexOf(document.activeElement);
      let next = null;
      if (e.key === "ArrowDown") next = all[(i + 1) % all.length];
      else if (e.key === "ArrowUp") next = all[(i - 1 + all.length) % all.length];
      else if (e.key === "Home") next = all[0];
      else if (e.key === "End") next = all[all.length - 1];
      else if (e.key === "Escape" || e.key === "Tab") { e.preventDefault(); close(); return; }
      if (next) { e.preventDefault(); next.focus(); }
    }

    // Shift+right-click: the browser's own menu; the map never sees it.
    container.addEventListener("contextmenu", (e) => { if (e.shiftKey) e.stopPropagation(); }, true);
    map.on("contextmenu", (e) => {
      if (e.originalEvent && e.originalEvent.shiftKey) return;
      if (e.originalEvent) e.originalEvent.preventDefault();
      if (ctx.busy && ctx.busy()) return;
      open(e.point, e.lngLat);
    });

    // A long press on touch.
    let timer = null;
    let start = null;
    const cancel = () => { clearTimeout(timer); timer = null; };
    const canvas = map.getCanvasContainer();
    canvas.addEventListener("touchstart", (e) => {
      cancel();
      if (e.touches.length !== 1) return;
      const t = e.touches[0];
      const r = canvas.getBoundingClientRect();
      start = { x: t.clientX - r.left, y: t.clientY - r.top };
      timer = setTimeout(() => {
        timer = null;
        if (ctx.busy && ctx.busy()) return;
        pressing = true;
        open(start, map.unproject([start.x, start.y]));
      }, LONG_PRESS);
    }, { passive: true });
    canvas.addEventListener("touchmove", (e) => {
      if (!timer || e.touches.length !== 1) return cancel();
      const t = e.touches[0];
      const r = canvas.getBoundingClientRect();
      if (Math.hypot(t.clientX - r.left - start.x, t.clientY - r.top - start.y) > SLOP) cancel();
    }, { passive: true });
    const release = () => {
      cancel();
      if (pressing) { pressing = false; quietUntil = performance.now() + QUIET; }
    };
    canvas.addEventListener("touchend", release, { passive: true });
    canvas.addEventListener("touchcancel", release, { passive: true });

    map.on("movestart", close);
    // Esc on the map closes the menu; the listener goes with the map's container.
    container.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });

    return { open, close };
  }

  const api = { attach, items, latLon, wkt, osmUrl };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailMapContext = api;
})(typeof window !== "undefined" ? window : globalThis);
