// The API page (#1489): the REST API of a dataset (#143) in Swagger UI, over its OpenAPI
// definition at `/{ds}/api/openapi.json`. The tools app shows it at /~/{ds}/api, the admin UI
// at /$/ui/api/{ds}. An ES module: the shell calls its render(ui, args).
//
// /$/ui/api/{dataset}[?preview=ID][&profile=IRI…]
//
// Swagger UI 5.34.0 (Apache-2.0) is built in, under the UI's vendor folder; it is loaded the
// first time the page opens. Its requests, the definition's and those of "Try it out", go out
// as the other tools' do: with the caller's credentials (the tools app's key, the admin UI's
// token and "view as") and, in the tools app, the dataset's shapes profile.

const enc = encodeURIComponent;
let ui = null;
/** What is shown: the dataset, the preview and the profiles; null when nothing is. */
let shown = null;
/** Swagger UI's script, once it is loading. */
let library = null;
/** Follows the page's theme while the page is shown. */
let themes = null;

const page = () => document.getElementById("page-api");

/** The definition's address: the dataset's, or with proposed shapes (`preview`, from the
 *  Shapes page), or read with shapes profiles. */
function definition(ds, preview, profiles, yaml = false) {
  const q = new URLSearchParams();
  if (preview) q.set("preview", preview);
  for (const p of profiles) q.append("profile", p);
  const s = q.toString();
  return "/" + enc(ds) + "/api/openapi." + (yaml ? "yaml" : "json") + (s ? "?" + s : "");
}

/** Loads Swagger UI's script and style sheet, once. */
function loadLibrary() {
  if (window.SwaggerUIBundle) return Promise.resolve();
  if (!library) {
    library = new Promise((resolve, reject) => {
      const css = document.createElement("link");
      css.rel = "stylesheet";
      css.href = ui.ctx.vendor("swagger-ui/swagger-ui.css");
      document.head.append(css);
      const script = document.createElement("script");
      script.src = ui.ctx.vendor("swagger-ui/swagger-ui-bundle.js");
      script.onload = () => resolve();
      script.onerror = () => { library = null; reject(new Error("Swagger UI could not be loaded.")); };
      document.head.append(script);
    });
  }
  return library;
}

/** Swagger UI's own dark theme (`html.dark-mode`) while the page is shown in a dark theme. */
function followTheme() {
  const root = document.documentElement;
  const apply = () => root.classList.toggle("dark-mode", root.getAttribute("data-theme") === "dark");
  apply();
  if (!themes) {
    themes = new MutationObserver(apply);
    themes.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
  }
}

/** Leaves the page: the other pages keep their own theme. */
function leave() {
  if (themes) { themes.disconnect(); themes = null; }
  document.documentElement.classList.remove("dark-mode");
}

/** The request as it leaves: the caller's credentials (those entered under Swagger UI's
 * Authorize come first) and, in the tools app, the profile. */
function outgoing(request) {
  request.url = ui.profiled(request.url);
  request.headers = { ...ui.requestHeaders(request.url), ...(request.headers || {}) };
  return request;
}

async function render(shared, args) {
  ui = shared;
  const { el } = ui;
  const root = page();
  let datasets = [];
  try {
    datasets = (await ui.api("GET", ui.ctx.datasets)).datasets.map((d) => d.name);
  } catch (e) { ui.fail(e); }
  let ds = args[0] ? decodeURIComponent(args[0]) : null;
  if (ui.unknownDataset?.(ds, datasets)) return;
  if (!ds || !datasets.includes(ds)) ds = datasets.length ? ui.preferred(datasets) : null;
  if (!ds) {
    leave();
    shown = null;
    root.replaceChildren(el("p", { class: "muted loading" }, "There is no dataset here yet."));
    return;
  }
  const q = new URLSearchParams(location.search);
  const wanted = q.get("preview");
  const preview = wanted && /^[0-9a-f]{32}$/.test(wanted) ? wanted : null;
  const profiles = q.getAll("profile").filter(Boolean);
  const key = JSON.stringify([ds, preview, profiles]);
  followTheme();
  if (shown === key && root.querySelector(".swagger-ui")) return;
  shown = key;
  const select = el("select", { id: "api-ds", onchange: (e) => ui.go("api/" + enc(e.target.value)) },
    datasets.map((d) => el("option", { value: d, selected: d === ds }, d)));
  const box = el("div", { class: "api-docs" }, el("p", { class: "muted loading" }, "Loading the API's definition…"));
  const json = definition(ds, preview, profiles);
  // The same records as GraphQL: its page in this app (#1493).
  const graphql = ui.ctx.link("graphql", ds);
  root.replaceChildren(
    el("div", { class: "query-bar" },
      // In the tools app the header's picker is the dataset's (#1418).
      ui.ctx.app === "tools" ? null : el("label", {}, "Dataset ", select),
      preview ? el("span", { class: "map-preview", role: "status" }, "Preview of proposed shapes, not saved. ",
        el("a", { href: ui.ctx.link("api", ds), "data-route": "" }, "The dataset's own API")) : null,
      el("span", { class: "grow" }),
      // Swagger UI links the JSON definition under its title.
      el("a", { class: "btn small", href: ui.profiled(definition(ds, preview, profiles, true)), target: "_blank", rel: "noopener", title: "The OpenAPI definition as YAML, for client generators and linters" }, "openapi.yaml"),
      graphql ? el("a", { class: "btn small", href: graphql, title: "The same records as a GraphQL schema" }, "GraphQL") : null,
      el("a", { class: "muted small", href: ui.ctx.vendor("swagger-ui/LICENSE"), target: "_blank", rel: "noopener" }, "Swagger UI licence")),
    box);
  try {
    await loadLibrary();
  } catch (e) {
    box.replaceChildren(el("p", { class: "error" }, e.message));
    return;
  }
  // Another dataset was picked while the library loaded.
  if (shown !== key) return;
  const mount = el("div", { class: "api-docs-ui" });
  box.replaceChildren(mount);
  // eslint-disable-next-line no-undef
  window.SwaggerUIBundle({
    url: json,
    domNode: mount,
    deepLinking: true,
    // Session cookies (browser sign-in) go with "Try it out", as with the other tools.
    withCredentials: true,
    defaultModelsExpandDepth: 0,
    // No badge from Swagger's online validator: the page asks nothing of another site.
    validatorUrl: null,
    requestInterceptor: outgoing,
  });
}

export { render, leave, definition };
