// Tests of the documentation site: the Markdown renderer, and builds of this checkout in which every
// link between pages, and every #section it names, leads somewhere.
// Run: node --test docs/site/test/*.test.mjs
import { after, test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { render, slugger, inline } from "../markdown.mjs";

const site = dirname(dirname(fileURLToPath(import.meta.url)));
const repo = dirname(dirname(site));
const temp = mkdtempSync(join(tmpdir(), "tripletrail-docs-"));
after(() => rmSync(temp, { recursive: true, force: true }));

const build = (name, ...args) => {
  const out = join(temp, name);
  execFileSync(process.execPath, [join(site, "build.mjs"), "--out", out, ...args], { stdio: "pipe" });
  return out;
};
const read = (...path) => readFileSync(join(...path), "utf8");

/** Copies of this checkout's pages, as docs.tripletrail.eu keeps them: one folder a version. */
const copies = (name, ...versions) => {
  const content = join(temp, name);
  for (const version of versions) {
    const to = join(content, version);
    mkdirSync(join(to, "python"), { recursive: true });
    cpSync(join(repo, "docs", "guide"), join(to, "docs", "guide"), { recursive: true });
    for (const f of readdirSync(join(repo, "docs"))) if (f.endsWith(".md")) cpSync(join(repo, "docs", f), join(to, "docs", f));
    cpSync(join(repo, "python", "README.md"), join(to, "python", "README.md"));
    writeFileSync(join(to, "SOURCE.json"), JSON.stringify({ tag: `v${version}.0` }));
  }
  return content;
};

/** The links of a built site that lead to no page, file or section. */
const broken = (out) => {
  const pages = readdirSync(out, { recursive: true }).filter((f) => f.endsWith(".html") && f !== "404.html").map((f) => join(out, f));
  const ids = new Map();
  const idsOf = (file) => ids.get(file) ?? ids.set(file, new Set([...read(file).matchAll(/ id="([^"]+)"/g)].map((m) => m[1]))).get(file);
  const found = [];
  for (const page of pages) {
    for (const [, href] of read(page).matchAll(/ href="([^"]+)"/g)) {
      if (/^[a-z]+:/i.test(href)) continue;
      const [path, anchor] = href.replace(/&amp;/g, "&").split("#");
      let target = path ? join(dirname(page), decodeURIComponent(path.split("?")[0])) : page;
      if (!existsSync(target)) target += ".html";
      const file = existsSync(target) && statSync(target).isDirectory() ? join(target, "index.html") : target;
      if (!existsSync(file)) found.push(`${relative(out, page)}: ${href} (no file)`);
      else if (anchor && file.endsWith(".html") && !idsOf(file).has(decodeURIComponent(anchor))) found.push(`${relative(out, page)}: ${href} (no section)`);
    }
  }
  return found;
};

test("headings get GitHub's anchors, repeats numbered", () => {
  const s = slugger();
  assert.equal(s("OGC API Features: data for GIS tools"), "ogc-api-features-data-for-gis-tools");
  assert.equal(s("`tripletrail serve` and Fuseki's names"), "tripletrail-serve-and-fusekis-names");
  assert.equal(s("Liège — Namur"), "liège--namur");
  assert.equal(s("Limits"), "limits");
  assert.equal(s("Limits"), "limits-1");
});

test("inline code, links, emphasis and escapes", () => {
  assert.equal(inline("Run `a <b> | c` now"), "Run <code>a &lt;b&gt; | c</code> now");
  assert.equal(inline("[the `x` page](x.md#y) and <https://e.org/a>", (h) => h.toUpperCase()),
    '<a href="X.MD#Y">the <code>x</code> page</a> and <a href="HTTPS://E.ORG/A">https://e.org/a</a>');
  assert.equal(inline("**bold**, *it*, snake_case_name and a\\|b"), "<strong>bold</strong>, <em>it</em>, snake_case_name and a|b");
  assert.equal(inline("<name> stays text"), "&lt;name&gt; stays text");
  assert.equal(inline('<a id="here"></a>The <a id="x" onclick="y"></a>'), '<a id="here"></a>The &lt;a id=&quot;x&quot; onclick=&quot;y&quot;&gt;&lt;/a&gt;');
});

test("lists, tables, code and the guide's test comments", () => {
  const { html, title, headings } = render([
    "# Title", "", "## Part", "",
    "- one", "- two with", "  more", "  - nested", "", "1. first", "2. second", "",
    "| A | B |", "|---|--:|", "| `x\\|y` | 2 |", "",
    "<!-- test: file shapes.ttl -->", "```turtle", "ex:a ex:b ex:c .", "```", "",
    "<!-- test: enterprise output -->", "```text", "done", "```",
  ].join("\n"));
  assert.equal(title, "Title");
  assert.deepEqual(headings, [{ level: 2, id: "part", text: "Part" }]);
  assert.match(html, /<ul><li>one<\/li><li>two with\nmore\n<ul><li>nested<\/li><\/ul><\/li><\/ul>/);
  assert.match(html, /<ol><li>first<\/li><li>second<\/li><\/ol>/);
  assert.match(html, /<td><code>x\|y<\/code><\/td><td style="text-align:right">2<\/td>/);
  assert.match(html, /<div class="code"><div class="code-bar"><span>shapes\.ttl<\/span><\/div><pre><code class="language-turtle">ex:a ex:b ex:c \.<\/code>/);
  assert.match(html, /<div class="code output enterprise">.*<span class="badge">Enterprise<\/span>/);
});

test("the pages of a release link to each other's files, and load nothing from elsewhere", () => {
  const out = build("release", "--ref", "v1.2.3");
  assert.deepEqual(broken(out), []);
  const page = read(out, "guide", "13-production.html");
  // Files, so that the pages also open from a disk.
  assert.match(page, /<a href="01-install\.html#check-a-download">/);
  assert.match(page, /<a class="brand" href="\.\.\/index\.html">/);
  assert.match(page, /https:\/\/github\.com\/Matdata-eu\/tripletrail\/blob\/v1\.2\.3\//);
  assert.doesNotMatch(page, /<(?:script|img)[^>]* src="(?:https?:)?\/\/|<link rel="(?:stylesheet|icon)" href="(?:https?:)?\/\/|rel="canonical"|Edit this page/);
  assert.doesNotMatch(read(out, "docs.css"), /url\("?(?:https?:)?\/\//);
  assert.ok(read(out, "search.js").startsWith("window.docsSearch = [{"));
  assert.ok(existsSync(join(out, "LICENSE.txt")) && existsSync(join(out, "fonts", "Barlow-OFL.txt")));
  for (const f of ["404.html", "robots.txt", "sitemap.xml"]) assert.ok(!existsSync(join(out, f)), f);
});

test("search engines get one address per page, the one the site serves", () => {
  const out = build("web", "--content", copies("one", "1.2"), "--url", "https://docs.example.org/");
  assert.deepEqual(broken(out), []);
  const urls = [...read(out, "sitemap.xml").matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => m[1]);
  assert.ok(urls.length > 20);
  for (const url of urls) {
    assert.doesNotMatch(url, /\.html$/);
    const path = new URL(url).pathname;
    const html = read(out, path === "/" ? "index.html" : `${path}.html`);
    assert.ok(html.includes(`<link rel="canonical" href="${url}">`), url);
    // The host answers these with a redirect.
    assert.doesNotMatch(html, / href="[^":]+\.html[#"]/, url);
  }
  assert.match(read(out, "404.html"), /<meta name="robots" content="noindex">/);
  assert.match(read(out, "robots.txt"), /^Disallow: \/cdn-cgi\/$/m);
});

test("the newest version is at the root, and an older one says so", () => {
  const out = build("versions", "--content", copies("two", "1.9", "1.10"), "--url", "https://docs.example.org", "--preview");
  assert.deepEqual(broken(out), []);
  const [newest, older] = [read(out, "guide", "01-install.html"), read(out, "1.9", "guide", "01-install.html")];
  assert.doesNotMatch(newest, /class="outdated"/);
  assert.match(older, /This is the documentation of v1\.9\.0\. <a href="\.\.\/\.\.\/guide\/01-install">/);
  assert.match(older, /<link rel="canonical" href="https:\/\/docs\.example\.org\/guide\/01-install">/);
  // The version menu's values are paths from the root, which each page names for docs.js.
  assert.match(older, /<option value="guide\/01-install">1\.10 /);
  assert.match(older, /<option value="1\.9\/guide\/01-install" selected>1\.9</);
  assert.match(older, /data-root="\.\.\/\.\.\/"/);
  assert.match(newest, /class="preview-banner"/);
  assert.match(read(out, "robots.txt"), /^Disallow: \/$/m);
});

test("a folder that holds something else is left alone", () => {
  const out = join(temp, "mine");
  mkdirSync(out);
  writeFileSync(join(out, "notes.txt"), "mine");
  const done = spawnSync(process.execPath, [join(site, "build.mjs"), "--out", out], { encoding: "utf8" });
  assert.equal(done.status, 2);
  assert.match(done.stderr, /is not empty/);
  assert.equal(read(out, "notes.txt"), "mine");
});
