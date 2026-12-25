// Builds the documentation site from the user guide and the reference pages, with Node's standard
// library only.
//
//   node docs/site/build.mjs --out DIR [--ref v1.1.0]
//
// writes the pages of this checkout: what each release has as tripletrail-docs-VERSION.tar.gz, for
// `tripletrail serve --docs-dir`. They work under any address, and opened from a disk. Links to
// files that are not published go to GitHub at --ref (default main).
//
//   node docs/site/build.mjs --out DIR --content DIR --url https://docs.tripletrail.eu [--preview]
//
// writes docs.tripletrail.eu, from copies of one or more versions: --content has a folder for each,
// <major.minor>/, with the files as in this repository and a SOURCE.json that names their tag. The
// newest version is served at the root, and each older one under /<version>/ too. With --url, links
// between pages are written as the host serves them (/guide/01-install), and search engines get the
// newest version only: the sitemap lists its pages, and an older version's page names the newest
// one as its canonical address. --preview puts a banner on the pages and keeps search engines out.
//
// Pages: the guide's README is the home page, its chapters are guide/<name>.html, the reference
// pages reference/<name>.html and the Python package reference/python.html.

import { readFileSync, writeFileSync, mkdirSync, readdirSync, cpSync, rmSync, existsSync, statSync } from "node:fs";
import { join, dirname, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { parseArgs } from "node:util";
import { render } from "./markdown.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = dirname(dirname(here));
const site = { product: "TripleTrail", domain: "tripletrail.eu", repo: "https://github.com/Matdata-eu/tripletrail" };
// Pages of docs/ that are not published: the notes of the first phase.
const UNPUBLISHED = new Set(["phase-0.md"]);

const { values: options } = parseArgs({ options: {
  out: { type: "string" }, ref: { type: "string", default: "main" }, content: { type: "string" },
  url: { type: "string" }, preview: { type: "boolean", default: false },
} });
if (!options.out || (options.content && !options.url)) {
  console.error("usage: node docs/site/build.mjs --out DIR [--ref TAG]\n" +
    "       node docs/site/build.mjs --out DIR --content DIR --url URL [--preview]");
  process.exit(2);
}
const out = resolve(options.out);
const siteUrl = options.url?.replace(/\/$/, "");
const preview = options.preview;

const semver = (v) => v.split(".").map(Number);
const versions = options.content
  ? readdirSync(options.content)
    .filter((v) => /^\d+\.\d+$/.test(v))
    .sort((a, b) => { const [x, y] = [semver(a), semver(b)]; return y[0] - x[0] || y[1] - x[1]; })
    .map((name) => {
      const src = resolve(options.content, name);
      const { tag } = JSON.parse(readFileSync(join(src, "SOURCE.json"), "utf8"));
      return { name, src, label: tag, ref: tag };
    })
  : [{ name: "", src: repo, label: checkoutVersion(), ref: options.ref }];
if (!versions.length) throw new Error(`no version in ${options.content}`);

// Only a folder that an earlier build wrote is replaced.
if (existsSync(out) && readdirSync(out).length && !existsSync(join(out, "docs.css"))) {
  console.error(`${out} is not empty, and not the output of an earlier build`);
  process.exit(2);
}
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
cpSync(join(here, "assets"), out, { recursive: true });
const hash = (f) => createHash("sha256").update(readFileSync(join(out, f))).digest("hex").slice(0, 10);
const assetHash = Object.fromEntries(["docs.css", "docs.js"].map((f) => [f, hash(f)]));

// A page's address as the host serves it: guide/x.html -> guide/x, index.html -> ./ (or nothing).
const clean = (path, home = "") => siteUrl
  ? path.replace(/(^|\/)index\.html(?=$|#)/, "$1").replace(/\.html(?=$|#)/, "").replace(/^(?=$|#)/, home)
  : path;
const cleanLinks = (html) => html.replace(/(\s(?:href|value)=")([^":?#]+\.html(?:#[^"]*)?)"/g, (_, attr, path) => `${attr}${clean(path, "./")}"`);

const sitemap = [];
let pageCount = 0;
let latestPages;
versions.forEach((version, n) => buildVersion(version, n === 0 ? "" : `${version.name}/`));
if (siteUrl) {
  writeFileSync(join(out, "robots.txt"), preview ? "User-agent: *\nDisallow: /\n" : `User-agent: *\nAllow: /\nDisallow: /cdn-cgi/\n\nSitemap: ${siteUrl}/sitemap.xml\n`);
  writeFileSync(join(out, "sitemap.xml"), `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${
    sitemap.map((u) => `  <url><loc>${siteUrl}/${u}</loc></url>`).join("\n")}\n</urlset>\n`);
} else {
  cpSync(join(repo, "LICENSE"), join(out, "LICENSE.txt"));
}
console.log(`built ${pageCount} pages of ${versions.map((v) => v.label).join(", ")} into ${out}${preview ? " (preview)" : ""}`);

function checkoutVersion() {
  const cargo = readFileSync(join(repo, "Cargo.toml"), "utf8");
  return `v${cargo.match(/^\[workspace\.package\][\s\S]*?^version = "([^"]+)"/m)[1]}`;
}

function buildVersion({ name, src, label, ref }, base) {
  const latest = versions[0].name;
  const github = (path) => `${site.repo}/${/\.[a-z0-9]+$/i.test(path) ? "blob" : "tree"}/${ref}/${path}`;

  // Repository path of each published page -> its path in the site.
  const pages = new Map();
  const md = (dir) => existsSync(join(src, dir)) ? readdirSync(join(src, dir)).filter((f) => f.endsWith(".md")).sort() : [];
  pages.set("docs/guide/README.md", "index.html");
  for (const f of md("docs/guide")) if (f !== "README.md") pages.set(`docs/guide/${f}`, `guide/${f.replace(/\.md$/, ".html")}`);
  for (const f of md("docs")) if (!UNPUBLISHED.has(f)) pages.set(`docs/${f}`, `reference/${f.replace(/\.md$/, ".html")}`);
  if (existsSync(join(src, "python/README.md"))) pages.set("python/README.md", "reference/python.html");
  latestPages ??= new Set(pages.values());
  // Files published as they are (the guide's sample data).
  const files = new Set();
  const walk = (dir) => { for (const f of readdirSync(join(src, dir))) { const p = `${dir}/${f}`; statSync(join(src, p)).isDirectory() ? walk(p) : files.add(p); } };
  if (existsSync(join(src, "docs/guide/data"))) walk("docs/guide/data");
  for (const f of files) cpSync(join(src, f), join(out, base, f.replace(/^docs\//, "")));

  // Render every page once to know its title and headings, then lay them out.
  const rendered = new Map();
  for (const [repoPath, sitePath] of pages) {
    const fromDir = posix.dirname(repoPath);
    const link = (href) => {
      if (/^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith("#")) return href;
      const [path, anchor] = href.split("#");
      const target = posix.normalize(posix.join(fromDir, decodeURI(path)));
      const frag = anchor !== undefined ? `#${anchor}` : "";
      const to = pages.get(target) ?? (files.has(target) ? target.replace(/^docs\//, "") : null);
      if (to) return posix.relative(posix.dirname(sitePath), to) + frag || `${posix.basename(to)}${frag}`;
      return github(target) + frag;
    };
    rendered.set(repoPath, { sitePath, ...render(readFileSync(join(src, repoPath), "utf8"), { link }) });
  }

  const guide = [...pages.keys()].filter((p) => p.startsWith("docs/guide/"));
  const reference = [...pages.keys()].filter((p) => !p.startsWith("docs/guide/"))
    .sort((a, b) => rendered.get(a).title.localeCompare(rendered.get(b).title));
  const search = [];

  for (const [repoPath, page] of rendered) {
    const rel = (to) => posix.relative(posix.dirname(page.sitePath), to) || posix.basename(to);
    const up = "../".repeat(page.sitePath.split("/").length - 1 + base.split("/").filter(Boolean).length);
    const item = (p) => {
      const r = rendered.get(p);
      return `<li><a href="${rel(r.sitePath)}"${p === repoPath ? ' aria-current="page"' : ""}>${esc(r.title)}</a></li>`;
    };
    const i = guide.indexOf(repoPath);
    const prev = i > 0 ? rendered.get(guide[i - 1]) : null, next = i >= 0 && i < guide.length - 1 ? rendered.get(guide[i + 1]) : null;
    const toc = page.headings.filter((h) => h.level === 2);
    const older = versions.length > 1
      ? `<label class="version">Version <select class="ctl" data-version>${versions.map((v, k) =>
        `<option value="${up}${k === 0 ? "" : `${v.name}/`}${page.sitePath}"${v.name === name ? " selected" : ""}>${v.name}${k === 0 ? " (latest)" : ""}</option>`).join("")}</select></label>`
      : `<span class="version">${esc(label)}</span>`;
    const html = layout({
      title: page.title,
      description: `${site.product} ${label}: ${page.title}.`,
      canonical: siteUrl && `${siteUrl}/${latestPages.has(page.sitePath) ? "" : base}${clean(page.sitePath)}`,
      up,
      version: older,
      outdated: name !== latest ? `<div class="outdated">This is the documentation of ${esc(label)}. <a href="${up}${page.sitePath}">Read the latest version.</a></div>` : "",
      nav: `<h2>User guide</h2><ul>${guide.map(item).join("")}</ul><h2>Reference</h2><ul>${reference.map(item).join("")}</ul>`,
      toc: toc.length ? `<h2>On this page</h2><ul>${toc.map((h) => `<li><a href="#${esc(h.id)}">${esc(h.text)}</a></li>`).join("")}</ul>` : "",
      body: page.html,
      pager: (prev || next) ? `<nav class="pager">${prev ? `<a class="prev" href="${rel(prev.sitePath)}"><span>Previous</span>${esc(prev.title)}</a>` : "<span></span>"}${
        next ? `<a class="next" href="${rel(next.sitePath)}"><span>Next</span>${esc(next.title)}</a>` : ""}</nav>` : "",
      // A copy that a server without internet access serves is not where to edit or report.
      edit: siteUrl ? `${site.repo}/blob/main/${repoPath}` : "",
      issue: `${site.repo}/issues/new?title=${encodeURIComponent(`docs: ${page.title}`)}`,
    });
    const file = join(out, base, page.sitePath);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, cleanLinks(html));
    if (!base) sitemap.push(clean(page.sitePath));
    pageCount++;

    // The search index: a page's title, and each section with the start of its text.
    const text = (s) => s.replace(/<[^>]+>/g, " ").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/\s+/g, " ").trim();
    const parts = page.html.split(/(?=<h[23] id=")/);
    for (const part of parts) {
      const h = part.match(/^<h([23]) id="([^"]*)">([\s\S]*?)<a class="anchor"/);
      search.push({ p: page.title, h: h ? text(h[3]) : "", u: clean(page.sitePath, "./") + (h ? `#${h[2]}` : ""), t: text(part.replace(/^<h[1-6][\s\S]*?<\/h[1-6]>/, "")).slice(0, 300) });
    }
  }
  // A script, not JSON, so that the search works in pages opened from a disk too.
  writeFileSync(join(out, base, "search.js"), `window.docsSearch = ${JSON.stringify(search)};\n`);

  if (siteUrl && !base) {
    writeFileSync(join(out, "404.html"), cleanLinks(layout({
      title: "Page not found", description: "", up: "/", version: "", outdated: "",
      nav: `<h2>User guide</h2><ul>${guide.map((p) => `<li><a href="/${rendered.get(p).sitePath}">${esc(rendered.get(p).title)}</a></li>`).join("")}</ul>`,
      toc: "", pager: "", edit: "", issue: "",
      body: `<h1>Page not found</h1><p>This page is not in the documentation. Try the search above, or start at <a href="/">the user guide</a>.</p>`,
    })));
  }
}

function esc(s) { return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;"); }

function layout(p) {
  const asset = (f) => `${p.up}${f}?v=${assetHash[f]}`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(p.title)} · ${esc(site.product)} docs</title>
<meta name="description" content="${esc(p.description)}">
${p.canonical ? `<link rel="canonical" href="${esc(p.canonical)}">` : '<meta name="robots" content="noindex">'}
<link rel="icon" href="${p.up}favicon.ico" sizes="16x16 32x32 48x48">
<link rel="icon" href="${p.up}icon.svg" type="image/svg+xml">
<meta name="color-scheme" content="light dark">
<script>try { const t = localStorage.getItem("tripletrail-theme"); if (t === "light" || t === "dark") document.documentElement.dataset.theme = t; } catch (e) {}</script>
<link rel="stylesheet" href="${asset("docs.css")}">
<script src="${asset("docs.js")}" defer data-root="${p.up}"></script>
</head>
<body class="docs">
${preview ? '<div class="preview-banner">Preview build. Not public yet.</div>' : ""}
<header class="site-header">
  <div class="docs-bar">
    <button class="ctl nav-btn" type="button" aria-controls="docs-nav" aria-expanded="false" aria-label="Chapters"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16"/></svg></button>
    <a class="brand" href="${siteUrl ? p.up || "./" : `${p.up}index.html`}"><img src="${p.up}icon.svg" alt="" width="26" height="26">${esc(site.product)} <span class="docs-word">docs</span></a>
    ${p.version}
    <div class="search" role="search"><input type="search" placeholder="Search the docs  /" aria-label="Search the docs" autocomplete="off" spellcheck="false"><ol class="search-results" hidden></ol></div>
    <div class="tools">
      <a class="ctl site-link" href="https://${esc(site.domain)}/">${esc(site.domain)}</a>
      <a class="ctl gh" href="${esc(site.repo)}" aria-label="Source on GitHub" title="Source on GitHub"><svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8z"/></svg></a>
      <button class="ctl theme" type="button" data-theme-toggle aria-label="Light or dark"><svg class="moon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg><svg class="sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg></button>
    </div>
  </div>
</header>
${p.outdated}
<div class="docs-grid">
  <nav class="docs-nav" id="docs-nav" aria-label="Chapters">${p.nav}</nav>
  <main class="doc">
${p.body}
${p.pager}
${p.edit ? `<p class="doc-foot"><a href="${esc(p.edit)}">Edit this page on GitHub</a> · <a href="${esc(p.issue)}">Report a problem with it</a></p>` : ""}
  </main>
  <aside class="docs-toc">${p.toc}</aside>
</div>
</body>
</html>
`;
}
