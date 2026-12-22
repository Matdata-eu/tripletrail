// The context a tool runs in (#41): where the server keeps its own resources, where the UI's
// assets are, and the links between pages. The tools in tools/ take every such path from here
// (`ui.ctx`), never from a `/$/…` of their own, so the same tools can run under another path
// (the tools app at `/~/`, #39). The admin UI makes one with the defaults; `base` is the path
// of `serve --base-path` (#588), which module imports and CSS links need in front (base.js
// puts it in front of what leaves through fetch, history and the elements' links).
// An ES module, which node loads too for the unit tests.
const enc = encodeURIComponent;
/** The pages of the tools app (#1334), at `/~/{ds}/{tool}`. */
const TOOLS = ["search", "map", "explore", "describe", "query", "api", "graphql"];
/** Where the user guide shows each page of the web UI: the top bar's Documentation button opens
 *  it, relative to the documentation site (`--docs-url`). `tools` is the tools app's start page;
 *  a page not named here opens the guide's home. The anchors are the headings' ids, as the
 *  documentation site and GitHub make them (ui/test/guide-links.test.js checks them). */
const GUIDE = Object.freeze({
  datasets: "guide/02-first-steps#look-around-in-the-web-ui",
  query: "guide/02-first-steps#ask-a-question",
  map: "guide/10-maps-and-apis#the-map-page",
  search: "guide/10-maps-and-apis#the-search-page",
  api: "guide/10-maps-and-apis#the-api-page",
  graphql: "guide/10-maps-and-apis#graphql",
  records: "guide/10-maps-and-apis#the-records-page",
  explore: "guide/10-maps-and-apis#the-explore-page",
  describe: "guide/10-maps-and-apis#describe-pages",
  shapes: "guide/10-maps-and-apis#the-shapes-page",
  import: "guide/07-lifting#import-a-file-in-the-web-ui",
  workbench: "guide/09-workbench",
  access: "guide/12-access-control",
  tasks: "guide/13-production#backups",
  server: "guide/13-production#monitoring",
  tools: "guide/10-maps-and-apis#the-tools-app-the-tools-without-the-admin-pages",
});
/** The guide's page on `page` of the web UI, relative to the documentation site: "" (its home)
 *  for a page the guide has no section on. */
const guidePage = (page) => (Object.hasOwn(GUIDE, page) ? GUIDE[page] : "");

/** A context: `base` the base path, `ui` the path of the pages, `server` of the server's own
 *  resources (`datasets`), `matgui` where MatGUI's files are, and `queryStore` the name
 *  MatGUI keeps the Query page's tabs under (the admin UI's and the tools app's apart).
 *  `app` is "admin" (pages at `{ui}{page}/{ds}`) or "tools" (the tools app, #1334: a tool at
 *  `{ui}{ds}/{tool}`, its start page at `{ui}`, and the admin pages at `admin`, when the
 *  server has the admin UI; else they have no link). `assets` is where the UI's files are
 *  (the vendor folder), the pages' path unless told otherwise. `datasets` is where the list
 *  of datasets is: the server's (`{server}datasets`) unless told otherwise; the tools app's is
 *  its public config (#1335). With `server` "", the server's own resources are not asked for
 *  (the tools app, which asks for nothing under `/$/`): `dataset` and `workspace` are null.
 *  `embed` (the tools app framed by another site, #47) keeps `embed=1` on its own pages. */
function create({ base = "", ui = "/$/ui/", server = "/$/", matgui = "/$/ui/vendor/matgui/", queryStore = "tripletrail-ui", app = "admin", admin = "", assets = ui, datasets = server + "datasets", embed = false } = {}) {
  const query = (q) => (q ? "?" + q : "");
  // An embedded view of the tools app (#47): its own pages keep `embed=1`.
  const embedded = (q) => {
    const s = q ? String(q) : "";
    return !embed || /(^|&)embed=1(&|$)/.test(s) ? query(s) : "?" + (s ? s + "&" : "") + "embed=1";
  };
  const named = (ds) => ds != null && ds !== "";
  /** Whether `path` already starts with the base path. */
  const underBase = (path) => !!base && (path === base || path.startsWith(base + "/"));
  const adminLink = (page, ds, q) => ui + page + (named(ds) ? "/" + enc(ds) : "") + query(q);
  const toolsLink = (page, ds, q) => {
    if (TOOLS.includes(page)) return named(ds) ? ui + enc(ds) + "/" + page + embedded(q) : ui + embedded("");
    return admin ? admin + page + (named(ds) ? "/" + enc(ds) : "") + query(q) : null;
  };
  return Object.freeze({
    /** "admin" or "tools": the app the page belongs to. */
    app,
    base,
    matgui,
    queryStore,
    /** The datasets the viewer may see (`GET`). */
    datasets,
    /** A dataset's own resource of the server (`profile`), or the dataset itself. */
    dataset: (ds, rest = "") => (server ? server + "datasets/" + enc(ds) + (rest ? "/" + rest : "") : null),
    /** A service of a Workbench workspace (`sparql`, `examples`). */
    workspace: (id, service) => (server ? server + "workspaces/" + enc(id) + "/" + service : null),
    /** A file the UI serves from its vendor folder (`maplibre/`), with the base path.
     *  `assets` is where the UI's files are, the pages' path unless told otherwise. The tools
     *  app reads it from its page, where the server already put the base path in front: it
     *  gets it only once. */
    vendor: (path = "") => (underBase(assets) ? "" : base) + assets + "vendor/" + path,
    /** A page of the UI: a tool (`query`, `search`, `map`, `explore`, `api`, `graphql`) or another page
     *  (`datasets`, `workbench`), of dataset `ds` when given, with the query string `q`.
     *  In the tools app, null for an admin page when the server has no admin UI. */
    link: app === "tools" ? toolsLink : adminLink,
  });
}

export { create, TOOLS, GUIDE, guidePage };
