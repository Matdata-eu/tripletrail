// The tools app's browser sign-in (enterprise#15): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");

// What the module reads at call time: the tab's storage, the page's address and the base path.
const stored = new Map();
globalThis.sessionStorage = {
  getItem: (k) => (stored.has(k) ? stored.get(k) : null),
  setItem: (k, v) => stored.set(k, String(v)),
  removeItem: (k) => stored.delete(k),
};
const went = [];
globalThis.location = { href: "https://data.example.org/~/kg/search", assign: (u) => went.push(u) };
globalThis.window = {};
const SignIn = require("../tools/sign-in.js");

test("the sign-in comes back to the page that asked, under the base path", () => {
  assert.strictEqual(SignIn.loginUrl("/$/sso/login?issuer=0", "/~/kg/map?x=1#a"),
    "/$/sso/login?issuer=0&return=%2F~%2Fkg%2Fmap%3Fx%3D1%23a");
  assert.strictEqual(SignIn.loginUrl("/$/sso/login", "/~/"), "/$/sso/login?return=%2F~%2F");
  window.ttUrl = (p) => "/tt" + p;
  assert.strictEqual(SignIn.loginUrl("/$/sso/login", "/tt/~/"), "/tt/$/sso/login?return=%2Ftt%2F~%2F");
  delete window.ttUrl;
});

test("a sign-in is not tried again from the same page at once: no loop", () => {
  stored.clear();
  went.length = 0;
  assert.strictEqual(SignIn.away("/~/kg/search", "/$/sso/login?issuer=0"), true);
  assert.deepStrictEqual(went, ["/$/sso/login?issuer=0&return=%2F~%2Fkg%2Fsearch"]);
  // Back with a sign-in that still may not read: the app asks instead of going round.
  assert.strictEqual(SignIn.away("/~/kg/search", "/$/sso/login?issuer=0"), false);
  // Another page goes.
  assert.strictEqual(SignIn.away("/~/kg/map", "/$/sso/login?issuer=0"), true);
  assert.strictEqual(went.length, 2);
});

test("an embedded view never leaves for a sign-in (#1362)", () => {
  stored.clear();
  went.length = 0;
  SignIn.disable();
  assert.strictEqual(SignIn.away("/~/kg/search?embed=1", "/$/sso/login?issuer=0"), false);
  assert.deepStrictEqual(went, []);
});
