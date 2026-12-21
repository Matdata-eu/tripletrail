// The Documentation button opens the guide where it shows the page (core/context.js GUIDE):
// each link names a chapter of docs/guide/ and, after `#`, the id of one of its headings, as
// the documentation site and GitHub make it.
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const { GUIDE, guidePage, TOOLS } = require("../core/context.js");

const GUIDE_DIR = path.join(__dirname, "../../../../docs/guide");
/** The heading ids of a chapter: lower case, without punctuation, spaces as `-`. */
function ids(chapter) {
  const text = fs.readFileSync(path.join(GUIDE_DIR, chapter + ".md"), "utf8").replace(/```[\s\S]*?```/g, "");
  return [...text.matchAll(/^#{1,6} (.+)$/gm)].map((m) =>
    m[1].replace(/`/g, "").toLowerCase().trim().replace(/[^\p{L}\p{N}\p{M} _-]/gu, "").replace(/ /g, "-"));
}

test("every guide link names a chapter and one of its headings", () => {
  for (const [page, link] of Object.entries(GUIDE)) {
    const [file, anchor] = link.split("#");
    assert.match(file, /^guide\/\d\d-[a-z-]+$/, page);
    const chapter = file.slice("guide/".length);
    assert.ok(fs.existsSync(path.join(GUIDE_DIR, chapter + ".md")), `${page}: ${chapter}.md`);
    if (anchor) assert.ok(ids(chapter).includes(anchor), `${page}: #${anchor} in ${chapter}.md`);
  }
});

test("every page of both apps has a guide page", () => {
  const admin = fs.readFileSync(path.join(__dirname, "../admin/index.html"), "utf8");
  const pages = [...admin.matchAll(/data-page="([a-z]+)"/g)].map((m) => m[1]);
  assert.ok(pages.length > 5, pages.join(", "));
  for (const page of [...pages, ...TOOLS, "tools"]) assert.notStrictEqual(guidePage(page), "", page);
});

test("a page the guide has no section on opens its home", () => {
  assert.strictEqual(guidePage("nothing"), "");
  assert.strictEqual(guidePage("toString"), "");
});
