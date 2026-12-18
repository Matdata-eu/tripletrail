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

test("other requests are left as they are", () => {
  // Another dataset, the app's own files, the admin API, another site, a profile already named.
  for (const url of ["/other/search/classes", "/~/config.json", "/$/ping", "https://tiles.example/kg/1/2/3.png",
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
    await Kit.fetcher(profileOf)("/kg/sparql", { method: "POST" });
    assert.deepStrictEqual(asked, [["/kg/sparql?profile=" + encodeURIComponent(P), { method: "POST" }]]);
  } finally {
    globalThis.fetch = real;
  }
});
