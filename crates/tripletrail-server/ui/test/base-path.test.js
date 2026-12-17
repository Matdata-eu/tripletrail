// base.js (#588) puts the base path in front of the root paths the web UI's scripts ask for,
// but not in front of `/cdn-cgi/`, which a CDN in front of the site (Cloudflare) answers at
// the root: its analytics beacon posted to `/tt/cdn-cgi/rum` and got a 404
// (tripletrail-demo#41). The script runs here as the server serves it with `--base-path /tt`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "..", "core", "base.js"), "utf8");

/** The script with `base` written in, run on a page of https://demo.example; its window. */
function load(base) {
  const script = SOURCE.replace('const BASE = "";', `const BASE = ${JSON.stringify(base)};`);
  assert.ok(SOURCE.includes('const BASE = "";'), "base.js keeps its BASE line");
  const opened = [];
  class XMLHttpRequest {
    open(method, url) {
      opened.push(url);
    }
  }
  const window = {
    fetch: async (input) => input,
    history: { pushState() {}, replaceState() {} },
    open: (url) => url,
  };
  const context = {
    window,
    location: { origin: "https://demo.example", pathname: `${base}/$/ui/` },
    history: window.history,
    XMLHttpRequest,
    URL,
    Request: class {},
    Element: class {},
    MutationObserver: class {
      observe() {}
    },
    document: { addEventListener() {} },
  };
  vm.runInNewContext(script, context);
  return { window, opened, XMLHttpRequest };
}

test("root paths of the server get the base path", () => {
  const { window } = load("/tt");
  assert.strictEqual(window.ttUrl("/kg/sparql"), "/tt/kg/sparql");
  assert.strictEqual(window.ttUrl("/$/ui/app.js"), "/tt/$/ui/app.js");
  assert.strictEqual(window.ttUrl("/tt/kg/sparql"), "/tt/kg/sparql");
  assert.strictEqual(window.ttUrl("https://demo.example/kg/ogc"), "https://demo.example/tt/kg/ogc");
  assert.strictEqual(window.ttUrl("//cdn.example/x.js"), "//cdn.example/x.js");
});

test("the CDN's /cdn-cgi/ path stays at the root", async () => {
  const { window, opened, XMLHttpRequest } = load("/tt");
  assert.strictEqual(window.ttUrl("/cdn-cgi/rum?"), "/cdn-cgi/rum?");
  assert.strictEqual(window.ttUrl("https://demo.example/cdn-cgi/rum"), "https://demo.example/cdn-cgi/rum");
  // Cloudflare's beacon posts with XMLHttpRequest; fetch goes the same way.
  new XMLHttpRequest().open("POST", "/cdn-cgi/rum?");
  assert.deepStrictEqual(opened, ["/cdn-cgi/rum?"]);
  assert.strictEqual(await window.fetch("/cdn-cgi/rum?"), "/cdn-cgi/rum?");
  assert.strictEqual(await window.fetch("/kg/sparql"), "/tt/kg/sparql");
});

test("without a base path nothing changes", () => {
  const { window } = load("");
  assert.strictEqual(window.ttUrl("/kg/sparql"), "/kg/sparql");
  assert.strictEqual(window.ttUrl("/cdn-cgi/rum?"), "/cdn-cgi/rum?");
});
