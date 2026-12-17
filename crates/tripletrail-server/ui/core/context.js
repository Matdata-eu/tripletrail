// The context a tool runs in (#41): where the server keeps its own resources, where the UI's
// assets are, and the links between pages. The tools in tools/ take every such path from here
// (`ui.ctx`), never from a `/$/…` of their own, so the same tools can run under another path
// (the tools app at `/~/`, #39). The admin UI makes one with the defaults; `base` is the path
// of `serve --base-path` (#588), which module imports and CSS links need in front (base.js
// puts it in front of what leaves through fetch, history and the elements' links).
// Loads as a classic script (`window.TripleTrailContext`) and in node for the unit tests.
(function (root) {
  const enc = encodeURIComponent;
  /** A context: `base` the base path, `ui` the path of the pages, `server` of the server's own
   *  resources (`datasets`), `matgui` where MatGUI's files are, and `queryStore` the name
   *  MatGUI keeps the Query page's tabs under (the admin UI's and the tools app's apart). */
  function create({ base = "", ui = "/$/ui/", server = "/$/", matgui = "/$/ui/vendor/matgui/", queryStore = "tripletrail-ui" } = {}) {
    const query = (q) => (q ? "?" + q : "");
    return Object.freeze({
      base,
      matgui,
      queryStore,
      /** The datasets the viewer may see (`GET`). */
      datasets: server + "datasets",
      /** A dataset's own resource of the server (`profile`), or the dataset itself. */
      dataset: (ds, rest = "") => server + "datasets/" + enc(ds) + (rest ? "/" + rest : ""),
      /** A service of a Workbench workspace (`sparql`, `examples`). */
      workspace: (id, service) => server + "workspaces/" + enc(id) + "/" + service,
      /** A file the UI serves from its vendor folder (`maplibre/`), with the base path. */
      vendor: (path = "") => base + ui + "vendor/" + path,
      /** A page of the UI: a tool (`query`, `search`, `map`, `explore`) or another page
       *  (`datasets`, `workbench`), of dataset `ds` when given, with the query string `q`. */
      link: (page, ds, q) => ui + page + (ds != null && ds !== "" ? "/" + enc(ds) : "") + query(q),
    });
  }
  const api = { create };
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.TripleTrailContext = api;
})(this);
