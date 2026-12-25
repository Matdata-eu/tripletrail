// The dot on the About button (admin/guide.js): a returning browser gets it when the latest
// release in whats-new.json is newer than the one it has seen, also when that was a release
// candidate (#1626). The script runs here on a page with only what it touches at its start.
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "..", "admin", "guide.js"), "utf8");

/** Whether the dot shows when `latest` is out and this browser has seen `seen`. */
async function dot(latest, seen) {
  let shown = null;
  const button = { addEventListener() {}, setAttribute() {}, classList: { toggle(name, on) { if (name === "has-news") shown = on; } } };
  const kept = new Map([["tripletrail-whats-new-seen", seen], ["tripletrail-theme", "dark"]]);
  vm.runInNewContext(SOURCE, {
    window: { addEventListener() {} },
    document: {
      currentScript: { dataset: {} },
      documentElement: { dataset: {} },
      body: { dataset: { page: "map" } },
      getElementById: () => button,
      querySelector: () => null,
      addEventListener() {},
    },
    localStorage: { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => kept.set(k, v) },
    MutationObserver: class { observe() {} },
    fetch: async () => ({ ok: true, json: async () => [{ version: latest, date: "2027-01-01" }] }),
  });
  await new Promise((done) => setImmediate(done));
  assert.notStrictEqual(shown, null, "the script decided on the dot");
  return shown;
}

test("a newer release shows the dot, and only then", async () => {
  for (const [newer, older] of [
    ["1.0.0", "1.0.0-rc.1"],
    ["1.0.0-rc.2", "1.0.0-rc.1"],
    ["1.0.0-rc.10", "1.0.0-rc.9"],
    ["1.0.0-rc.1", "0.7.0"],
    ["1.0.0", "1.0.0-dev"],
    ["1.0.1-dev", "1.0.0"],
    ["0.10.0", "0.9.1"],
  ]) {
    assert.strictEqual(await dot(newer, older), true, `${newer} after ${older}`);
    assert.strictEqual(await dot(older, newer), false, `${older} after ${newer}`);
  }
});

test("the release this browser has seen shows no dot", async () => {
  for (const v of ["1.0.0", "1.0.0-rc.1", "1.0.0-dev"]) assert.strictEqual(await dot(v, v), false, v);
});

test("a version that can't be read breaks nothing", async () => {
  // Opening What's new then keeps a version that can be read.
  for (const v of ["", "soon", "1..0", "undefined"]) assert.strictEqual(await dot("1.0.0", v), true, v);
  for (const v of ["soon", {}]) assert.strictEqual(await dot(v, "1.0.0"), false, String(v));
  assert.strictEqual(await dot("soon", "soon"), false);
});
