// The tools' requests to a dataset carry its shapes profile (#1401):
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");

globalThis.location = { href: "https://data.example.org/~/kg/search", origin: "https://data.example.org" };
const Kit = require("../core/kit.js");

const P = "https://example.org/profile/rail";
const profileOf = (ds) => (ds === "kg" ? P : null);
const profiled = (url) => Kit.profiled(url, profileOf);

test("a request to a dataset with a profile carries it, and keeps its form", () => {
  assert.strictEqual(profiled("/kg/search/classes"), "/kg/search/classes?profile=" + encodeURIComponent(P));
  assert.strictEqual(profiled("/kg/describe?iri=x#top"), "/kg/describe?iri=x&profile=" + encodeURIComponent(P) + "#top");
  assert.strictEqual(profiled("https://data.example.org/kg/tiles/style.json"),
    "https://data.example.org/kg/tiles/style.json?profile=" + encodeURIComponent(P));
});

test("under a base path, the dataset follows the base (#588)", () => {
  const at = (url) => Kit.profiled(url, profileOf, "/tt");
  assert.strictEqual(at("https://data.example.org/tt/kg/tiles/1/2/3.pbf"),
    "https://data.example.org/tt/kg/tiles/1/2/3.pbf?profile=" + encodeURIComponent(P));
  // A path the page's fetch puts the base in front of later.
  assert.strictEqual(at("/kg/search/classes"), "/kg/search/classes?profile=" + encodeURIComponent(P));
  // The base itself is no dataset.
  assert.strictEqual(Kit.profiled("https://data.example.org/kg/search/x", (ds) => (ds === "kg" ? null : P), "/kg"),
    "https://data.example.org/kg/search/x");
});

test("other requests are left as they are", () => {
  // Another dataset, a service that is no reader, the app's own files, the admin API, another
  // site, a profile already named.
  for (const url of ["/other/search/classes", "/kg/sparql", "/kg/query?query=x", "/kg/update", "/kg/data",
    "/~/config.json", "/$/ping", "https://tiles.example/kg/1/2/3.png",
    "/kg/search/classes?profile=https%3A%2F%2Fexample.org%2Fother", null]) {
    assert.strictEqual(profiled(url), url);
  }
  assert.strictEqual(Kit.profiled("/kg/search/classes", null), "/kg/search/classes");
});

test("the fetcher sends what profiled gives", async () => {
  const asked = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url, opts) => { asked.push([url, opts]); return { ok: true }; };
  try {
    await Kit.fetcher(profileOf)("/kg/search/classes", { method: "GET" });
    await Kit.fetcher(profileOf)("/kg/sparql", { method: "POST" });
    assert.deepStrictEqual(asked, [["/kg/search/classes?profile=" + encodeURIComponent(P), { method: "GET" }],
      ["/kg/sparql", { method: "POST" }]]);
  } finally {
    globalThis.fetch = real;
  }
});

test("a static bundle's server counts as this page's server, with its path (#47)", () => {
  globalThis.TT_BUNDLE = { endpoint: "https://tt.example.net/data" };
  try {
    // The server's own answers name its origin: a style's tiles, a describe page.
    assert.strictEqual(profiled("https://tt.example.net/data/kg/tiles/1/2/3.pbf"),
      "https://tt.example.net/data/kg/tiles/1/2/3.pbf?profile=" + encodeURIComponent(P));
    // Another path on that origin is not the server's; nor is another site.
    assert.strictEqual(profiled("https://tt.example.net/kg/tiles/1/2/3.pbf"), "https://tt.example.net/kg/tiles/1/2/3.pbf");
    assert.strictEqual(profiled("https://tiles.example/kg/1/2/3.png"), "https://tiles.example/kg/1/2/3.png");
    // The bundle's own paths still go as before (boot.js sends them to the server after).
    assert.strictEqual(profiled("/kg/search/classes"), "/kg/search/classes?profile=" + encodeURIComponent(P));
  } finally {
    delete globalThis.TT_BUNDLE;
  }
});
