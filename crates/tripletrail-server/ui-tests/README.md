# Browser tests of the web UI

What a user sees in the five reading tools (Search, Map, Explore, Describe, Query), opened in
Chromium on the guide's sample network (`docs/guide/data/network.ttl`). Playwright (Apache-2.0),
axe-core and @axe-core/playwright (both MPL-2.0, used unmodified; approved by Mathias on
2026-12-17 as test-only dependencies) are dev and CI dependencies only: nothing here is part of
the server or its image.

```sh
cargo build -p tripletrail-server
cd crates/tripletrail-server/ui-tests
npm install --no-package-lock
npx playwright install chromium   # once
node --test
```

`a11y.mjs` checks a page against the WCAG 2.1 AA rules a script can check: accessible names,
labels that are not only placeholders, unique ids, text contrast, visible keyboard focus and
the page's language. `test/tools-a11y.test.mjs` runs it on every tool of the tools app in both
themes (#46), together with axe-core's WCAG 2.0 and 2.1 A and AA rules, and tests the map's and
Explore's text alternatives and keyboard use. The Query page leaves out four axe rules that
MatGUI itself fails, until Matdata-eu/MatGUI#285 is fixed.

`TRIPLETRAIL_BIN` names another `tripletrail` binary (`target/debug/tripletrail` by default).
The page may reach only the test's server: other requests, such as the map's base tiles, are
refused, so the tests need no network.
