// The Map page's context menu (#1216): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const m = require("../tools/map-context.js");

const fakeMap = { easeTo() {}, getZoom: () => 12.6, getMaxZoom: () => 22 };
const ui = { copyText() {}, toast() {} };
const ids = (list) => list.map((x) => (x === "-" ? "-" : x.id));

test("the place is written as lat, lon and as WKT, to 5 decimals", () => {
  assert.strictEqual(m.latLon([4.357123456, 50.8456]), "50.84560, 4.35712");
  assert.strictEqual(m.wkt([-0.1, 51.5]), "POINT(-0.10000 51.50000)");
});

test("OpenStreetMap opens at the place, the zoom rounded and kept within 0 to 19", () => {
  assert.strictEqual(m.osmUrl([4.3571, 50.8456], 12.6), "https://www.openstreetmap.org/?mlat=50.84560&mlon=4.35710#map=13/50.84560/4.35710");
  assert.match(m.osmUrl([0, 0], 22), /#map=19\//);
});

test("items that do not apply are left out, and so are stray separators", () => {
  // No tools and nothing under the point: copy, then the view items.
  assert.deepStrictEqual(ids(m.items({ map: fakeMap, ui, tools: null, hasFeatures: () => false }, [4, 50], { x: 0, y: 0 })),
    ["copy", "copy-wkt", "-", "center", "zoom", "osm"]);
  const tools = { epsg: () => "31370", project: async () => "", measureFrom() {}, near() {}, nearDistance: () => 250 };
  assert.deepStrictEqual(ids(m.items({ map: fakeMap, ui, tools, hasFeatures: () => true, whatsHere() {} }, [4, 50], { x: 0, y: 0 })),
    ["copy", "copy-wkt", "copy-epsg", "-", "here", "measure", "near", "-", "center", "zoom", "osm"]);
  // No EPSG code in the Tools panel: no item for it.
  assert.ok(!ids(m.items({ map: fakeMap, ui, tools: { ...tools, epsg: () => "" } }, [4, 50], { x: 0, y: 0 })).includes("copy-epsg"));
});
