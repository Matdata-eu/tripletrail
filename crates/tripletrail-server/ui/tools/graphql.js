// The GraphQL page (#1493): a query editor over a dataset's GraphQL endpoint (#144) at
// `/{ds}/graphql`. The tools app shows it at /~/{ds}/graphql, the admin UI at
// /$/ui/graphql/{ds}. An ES module: the shell calls its render(ui, args).
//
// The editor is CodeMirror 6 with cm6-graphql (MIT, from the GraphiQL project), in the UI's
// vendored CodeMirror bundle, loaded the first time the page opens. With the dataset's schema
// from introspection it completes fields, arguments and types (Ctrl+Space), marks what the
// schema does not have, and Ctrl+click (Cmd+click) on a field shows it in the schema list.
// Examples are written from the schema and the dataset's first record, so they run as they are.

const enc = encodeURIComponent;
let ui = null;
/** What is shown: the dataset and profiles; null when nothing is. */
let shown = null;
/** The editor, the schema and the examples of the dataset shown. */
let view = null;
let schema = null;
let examples = [];
/** CodeMirror's script, once it is loading. */
let library = null;
/** Counts the renders: one that a newer render replaced stops at its next step. */
let generation = 0;

const page = () => document.getElementById("page-graphql");
const endpoint = (ds) => "/" + enc(ds) + "/graphql";
const KEY = "tripletrail-graphql-"; // + dataset + "-query" or "-vars", in localStorage

function stored(ds, what) {
  try { return localStorage.getItem(KEY + ds + "-" + what); } catch (e) { return null; }
}
function store(ds, what, value) {
  try { localStorage.setItem(KEY + ds + "-" + what, value); } catch (e) { /* a private window */ }
}

/** Loads the vendored CodeMirror (with cm6-graphql and graphql-js), once. */
function loadLibrary() {
  if (window.CM && window.CM.graphql) return Promise.resolve();
  if (!library) {
    library = new Promise((resolve, reject) => {
      const script = document.createElement("script");
      script.src = ui.ctx.vendor("codemirror/codemirror.min.js");
      script.onload = () => resolve();
      script.onerror = () => { library = null; reject(new Error("The editor could not be loaded.")); };
      document.head.append(script);
    });
  }
  return library;
}

/** Posts a GraphQL request to the dataset, as the other tools ask: the caller's credentials
 *  and, in the tools app, the dataset's shapes profile. The answer's JSON, or one error. */
async function post(ds, body) {
  const url = ui.profiled(endpoint(ds));
  let r;
  try {
    r = await ui.fetch(url, {
      method: "POST",
      credentials: "same-origin",
      headers: { ...ui.requestHeaders(url), "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify(body),
    });
  } catch (e) {
    return { errors: [{ message: "The server could not be reached: " + e.message }] };
  }
  const text = await r.text();
  try { return JSON.parse(text); } catch (e) { return { errors: [{ message: r.status + " " + text }] }; }
}

// ---------- types ----------

/** The named type under lists and non-nulls. */
const named = (t) => window.CM.getNamedType(t);
const isLeaf = (t) => window.CM.isLeafType(named(t));

/** The list fields of the query type: a connection with `nodes`, and the record type. */
function lists(s) {
  const q = s.getQueryType();
  if (!q) return [];
  return Object.values(q.getFields()).flatMap((f) => {
    const t = named(f.type);
    const nodes = window.CM.isObjectType(t) && t.getFields().nodes;
    return nodes && t.name.endsWith("Connection") ? [{ field: f, record: named(nodes.type) }] : [];
  });
}

/** The record field of the query type that reads one record of `record`, by id. */
function single(s, record) {
  const q = s.getQueryType();
  return q ? Object.values(q.getFields()).find((f) => named(f.type) === record && f.args.some((a) => a.name === "id")) : null;
}

/** A selection of a record type's keys but those in `skip`: its values, and a reference's id and
 *  label, one level. */
function selection(type, indent, depth = 0, skip = []) {
  const pad = "  ".repeat(indent + 1);
  const lines = Object.values(type.getFields()).filter((f) => !skip.includes(f.name)).flatMap((f) => {
    if (isLeaf(f.type)) return [pad + f.name];
    if (depth > 0) return [];
    const inner = named(f.type);
    if (!window.CM.isObjectType(inner)) return [];
    const keys = ["id", "label"].filter((k) => inner.getFields()[k] && isLeaf(inner.getFields()[k].type));
    return keys.length ? [pad + f.name + " { " + keys.join(" ") + " }"] : [];
  });
  return "{\n" + lines.join("\n") + "\n" + "  ".repeat(indent) + "}";
}

/** The keys of a record type that its list's filter takes, as text, not `id`. */
function filterKeys(list) {
  const arg = list.field.args.find((a) => a.name === "filter");
  if (!arg || !window.CM.isInputObjectType(named(arg.type))) return [];
  const keys = named(arg.type).getFields();
  return Object.keys(keys).filter((k) => k !== "id" && k !== "type" && named(keys[k].type).name === "String");
}

/** The key to filter `list` on in the example: one with a value in the first record, a code or
 *  name rather than its label, which the text search example has. */
function filterKey(list, node) {
  const keys = filterKeys(list).filter((k) => node && typeof node[k] === "string" && !/^[a-z]+:\/\//i.test(node[k]));
  return keys.find((k) => k !== "label") || keys[0] || null;
}

/** A GraphQL literal of a JSON value. */
const literal = (v) => (typeof v === "string" ? JSON.stringify(v) : String(v));

/**
 * The examples of a schema: each a title, a query and variables (JSON text). Those that need a
 * value (an id, a key's value) take it from `first`, the first record of the first list, read
 * with the example's own key; without one they say what to fill in.
 */
function examplesOf(s, first) {
  const all = lists(s);
  if (!all.length) {
    return [{ title: "The schema's types", query: "# The dataset has no classes with shapes yet: its schema has only the built-in types.\n{\n  __schema {\n    types { name kind }\n  }\n}\n", vars: "{}" }];
  }
  // The list of the first record, else the first.
  const list = (first && all.find((l) => l.field.name === first.list)) || all[0];
  const name = list.field.name;
  const record = list.record;
  const record1 = first && first.list === name ? first.node : null;
  const skip = (record1 && first.empty) || [];
  const out = [];
  out.push({
    title: `The first 10 records of ${name}`,
    query: `# The first 10 records of ${name}, with the keys they have.\n# Ctrl+Space lists the keys you can ask for, Ctrl+Enter runs.\n{\n  ${name}(first: 10) {\n    nodes ${selection(record, 2, 0, skip)}\n  }\n}\n`,
    vars: "{}",
  });
  const one = single(s, record);
  if (one) {
    out.push({
      title: `One record by id (${one.name})`,
      query: `# One record by its IRI, given as a variable (see Variables).\nquery One($id: ID!) {\n  ${one.name}(id: $id) ${selection(record, 1, 0, skip)}\n}\n`,
      vars: JSON.stringify({ id: record1 && record1.id ? record1.id : "https://…" }, null, 2),
    });
  }
  const key = filterKey(list, record1);
  if (key) {
    out.push({
      title: `Filter ${name} on ${key}`,
      query: `# The records whose ${key} is a given value: filter takes any of the keys.\n{\n  ${name}(filter: { ${key}: ${literal(record1[key])} }) {\n    nodes { id ${key} }\n  }\n}\n`,
      vars: "{}",
    });
  }
  if (list.field.args.some((a) => a.name === "q")) {
    const label = record1 && typeof record1.label === "string" ? record1.label.split(/\s+/)[0] : null;
    out.push({
      title: `Search ${name} by text`,
      query: `# The records whose labels match the words of q, as the Search page finds them.\n{\n  ${name}(q: ${JSON.stringify(label || "…")}, first: 10) {\n    nodes { id label }\n  }\n}\n`,
      vars: "{}",
    });
  }
  out.push({
    title: `Page through ${name}`,
    query: `# Pages of 5. For the next page, add after: "…" with the endCursor of this one.\n{\n  ${name}(first: 5) {\n    nodes { id }\n    pageInfo { hasNextPage endCursor }\n  }\n}\n`,
    vars: "{}",
  });
  // A reference: a key whose value is a record, asked for with its own keys.
  for (const l of [list, ...all.filter((x) => x !== list)]) {
    const ref = Object.values(l.record.getFields()).find((f) => window.CM.isObjectType(named(f.type)) && !named(f.type).name.endsWith("Connection"));
    if (!ref) continue;
    out.push({
      title: `Follow a reference (${ref.name}) from ${l.field.name}`,
      query: `# A reference is an object: ask for the keys of the record it refers to.\n{\n  ${l.field.name}(first: 5) {\n    nodes {\n      id\n      ${ref.name} ${selection(named(ref.type), 3, 1)}\n    }\n  }\n}\n`,
      vars: "{}",
    });
    break;
  }
  out.push({
    title: "The schema's types",
    query: "# Every GraphQL schema describes itself: the types of this one.\n{\n  __schema {\n    queryType { name }\n    types { name kind description }\n  }\n}\n",
    vars: "{}",
  });
  return out;
}

/** The first record of a list, with its text keys: of the first list whose record has a label,
 *  else of the first with a record. Null when the dataset has none. */
async function firstRecord(ds, s) {
  let found = null;
  for (const l of lists(s).slice(0, 8)) {
    const fields = l.record.getFields();
    const keys = ["id", "label", ...filterKeys(l)].filter((k, i, a) => a.indexOf(k) === i && fields[k] && isLeaf(fields[k].type));
    const answer = await post(ds, { query: `{ ${l.field.name}(first: 1) { nodes { ${keys.join(" ")} } } }` });
    const node = answer.data && answer.data[l.field.name] && answer.data[l.field.name].nodes[0];
    if (!node) continue;
    if (typeof node.label === "string") return { list: l.field.name, node };
    found = found || { list: l.field.name, node };
  }
  return found;
}

/** The keys that none of the first 10 records of `list` has a value for, such as a geometry that
 *  is a blank node (#1582): the examples leave them out. */
async function emptyKeys(ds, s, list) {
  const l = lists(s).find((x) => x.field.name === list);
  const answer = await post(ds, { query: `{ ${list}(first: 10) { nodes ${selection(l.record, 0)} } }` });
  const nodes = (answer.data && answer.data[list] && answer.data[list].nodes) || [];
  const empty = (v) => v == null || (Array.isArray(v) && !v.length);
  return nodes.length ? Object.keys(nodes[0]).filter((k) => nodes.every((n) => empty(n[k]))) : [];
}

// ---------- the editor ----------

function extensions(ds, run, showInDocs) {
  const CM = window.CM;
  const t = CM.tags;
  const highlight = CM.HighlightStyle.define([
    { tag: [t.keyword, t.definitionKeyword, t.modifier], color: "var(--cm-keyword)", fontWeight: "600" },
    { tag: [t.bool, t.null, t.special(t.name)], color: "var(--cm-atom)" },
    { tag: t.string, color: "var(--cm-string)" },
    { tag: [t.integer, t.float, t.number], color: "var(--cm-number)" },
    { tag: [t.comment, t.lineComment], color: "var(--cm-comment)", fontStyle: "italic" },
    { tag: t.variableName, color: "var(--cm-variable)" },
    { tag: [t.typeName, t.definition(t.typeName)], color: "var(--cm-type)" },
    { tag: [t.propertyName, t.definition(t.propertyName)], color: "var(--cm-property)" },
  ]);
  return [
    CM.lineNumbers(), CM.history(), CM.drawSelection(), CM.bracketMatching(), CM.closeBrackets(), CM.indentOnInput(),
    CM.syntaxHighlighting(highlight), CM.lintGutter(),
    CM.graphql(schema || undefined, { onShowInDocs: showInDocs }),
    CM.autocompletion({ activateOnTyping: true }),
    CM.keymap.of([{ key: "Mod-Enter", run: () => { run(); return true; } }, { key: "Shift-Mod-p", run: () => { prettify(); return true; } },
      ...CM.closeBracketsKeymap, ...CM.completionKeymap, ...CM.lintKeymap, ...CM.defaultKeymap, ...CM.historyKeymap, CM.indentWithTab]),
    CM.EditorView.updateListener.of((u) => { if (u.docChanged) store(ds, "query", u.state.doc.toString()); }),
    CM.EditorView.contentAttributes.of({ "aria-label": "GraphQL query", tabindex: "0" }),
    CM.EditorView.theme({ "&": { height: "100%" }, ".cm-scroller": { fontFamily: "var(--mono)", fontSize: "13px" } }),
  ];
}

/** The query, laid out again by graphql-js (comments are dropped, so the user is asked). */
function prettify() {
  if (!view) return;
  const text = view.state.doc.toString();
  let out;
  try { out = window.CM.printGraphql(window.CM.parseGraphql(text)) + "\n"; } catch (e) {
    ui.toast("The query does not parse: " + e.message, "bad");
    return;
  }
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: out } });
}

/** Leaves the page: nothing runs in the background. */
function leave() { /* the editor stays for when the page comes back */ }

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
    shown = null;
    view = null;
    generation++;
    root.replaceChildren(el("p", { class: "muted loading" }, "There is no dataset here yet."));
    return;
  }
  const profiles = new URLSearchParams(location.search).getAll("profile").filter(Boolean);
  const key = JSON.stringify([ds, profiles]);
  if (shown === key && root.querySelector(".gq-main")) return;
  shown = key;
  const mine = ++generation;
  const stale = () => mine !== generation;
  view = null;
  schema = null;
  examples = [];

  const select = el("select", { id: "gq-ds", onchange: (e) => ui.go("graphql/" + enc(e.target.value)) },
    datasets.map((d) => el("option", { value: d, selected: d === ds }, d)));
  const pick = el("select", { id: "gq-examples", "aria-label": "Examples", disabled: "" }, el("option", { value: "" }, "Examples…"));
  const time = el("span", { class: "muted small", id: "gq-time", role: "status" });
  const runButton = el("button", { class: "btn primary", type: "button", id: "gq-run", title: "Ctrl+Enter" }, "Run");
  const prettyButton = el("button", { class: "btn", type: "button", id: "gq-prettify", title: "Shift+Ctrl+P. Comments are dropped." }, "Prettify");
  const vars = el("textarea", { id: "gq-vars", class: "gq-vars", spellcheck: "false", "aria-label": "Variables (JSON)" });
  const out = el("pre", { id: "gq-out", class: "gq-out muted", tabindex: "0", "aria-label": "Answer", "aria-live": "polite" }, "Run a query to see its answer.");
  const editorBox = el("div", { class: "gq-editor", id: "gq-editor" }, el("p", { class: "muted loading" }, "Loading the editor…"));
  const schemaBox = el("div", { class: "gq-schema", id: "gq-schema" }, el("p", { class: "muted loading" }, "Reading the schema…"));
  const rest = ui.ctx.link("api", ds);
  root.replaceChildren(
    el("div", { class: "query-bar gq-bar" },
      // In the tools app the header's picker is the dataset's (#1418).
      ui.ctx.app === "tools" ? null : el("label", {}, "Dataset ", select),
      pick,
      el("span", { class: "grow" }),
      time, prettyButton, runButton,
      rest ? el("a", { class: "btn small", href: rest, "data-route": "", title: "The same records as a REST API, with its OpenAPI definition" }, "REST API") : null),
    el("div", { class: "gq-main" },
      el("section", { class: "gq-pane", "aria-labelledby": "gq-schema-h" }, el("h2", { id: "gq-schema-h" }, "Schema"), schemaBox),
      el("section", { class: "gq-pane", "aria-labelledby": "gq-query-h" },
        el("h2", { id: "gq-query-h" }, "Query ", el("span", { class: "muted small gq-hint" }, "Ctrl+Space completes, Ctrl+Enter runs")),
        editorBox,
        el("h2", { id: "gq-vars-h" }, "Variables (JSON)"), vars),
      el("section", { class: "gq-pane", "aria-labelledby": "gq-out-h" }, el("h2", { id: "gq-out-h" }, "Answer"), out)));
  vars.value = stored(ds, "vars") || "{}";
  vars.addEventListener("input", () => store(ds, "vars", vars.value));

  const run = async () => {
    if (!view) return;
    let variables;
    try { variables = JSON.parse(vars.value.trim() || "{}"); } catch (e) {
      out.className = "gq-out error";
      out.textContent = "The variables are not JSON: " + e.message;
      return;
    }
    out.className = "gq-out muted";
    out.textContent = "Running…";
    const started = performance.now();
    const answer = await post(ds, { query: view.state.doc.toString(), variables });
    if (stale()) return;
    time.textContent = Math.round(performance.now() - started) + " ms";
    out.className = answer.errors ? "gq-out error" : "gq-out";
    out.textContent = JSON.stringify(answer, null, 2);
  };
  runButton.addEventListener("click", run);
  prettyButton.addEventListener("click", prettify);
  vars.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); run(); } });

  try {
    await loadLibrary();
  } catch (e) {
    editorBox.replaceChildren(el("p", { class: "error" }, e.message));
    return;
  }
  if (stale()) return;
  const CM = window.CM;
  // The schema, read under the caller's access.
  const answer = await post(ds, { query: CM.getIntrospectionQuery({ descriptions: true }) });
  if (stale()) return;
  if (answer.data) {
    try { schema = CM.buildClientSchema(answer.data); } catch (e) { answer.errors = [{ message: e.message }]; }
  }
  const showInDocs = (field, type, parent) => reveal(schemaBox, parent || type, field);
  editorBox.replaceChildren();
  const editorWrap = el("div", { class: "gq-cm" });
  editorBox.append(editorWrap);
  const saved = stored(ds, "query");
  view = new CM.EditorView({
    parent: editorWrap,
    state: CM.EditorState.create({ doc: saved || "", extensions: extensions(ds, run, showInDocs) }),
  });
  if (!schema) {
    schemaBox.replaceChildren(el("p", { class: "error" }, (answer.errors || []).map((e) => e.message).join("\n") || "The schema could not be read."));
    return;
  }
  const first = await firstRecord(ds, schema).catch(() => null);
  if (stale()) return;
  if (first) first.empty = await emptyKeys(ds, schema, first.list).catch(() => []);
  if (stale()) return;
  examples = examplesOf(schema, first);
  const use = (ex) => {
    vars.value = ex.vars;
    store(ds, "vars", ex.vars);
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: ex.query } });
    view.focus();
  };
  pick.replaceChildren(el("option", { value: "" }, "Examples…"), ...examples.map((ex, i) => el("option", { value: String(i) }, ex.title)));
  pick.removeAttribute("disabled");
  pick.addEventListener("change", () => {
    const ex = examples[Number(pick.value)];
    if (ex) use(ex);
    pick.value = "";
  });
  // A first visit starts from the first example.
  if (!saved) use(examples[0]);
  drawSchema(schemaBox, use);
}

// ---------- the schema list ----------

/** The query type's fields, each with its arguments and its record type's keys. */
function drawSchema(box, use) {
  const { el } = ui;
  const typeLabel = (t) => String(t);
  const q = schema.getQueryType();
  const items = q ? Object.values(q.getFields()) : [];
  const byList = new Map(lists(schema).map((l) => [l.field.name, l]));
  box.replaceChildren(
    el("p", { class: "muted small gq-schema-help" }, "Each class is a list and a field for one record. Ctrl+click a field in the query to find it here."),
    ...items.map((f) => {
      const list = byList.get(f.name);
      const record = list ? list.record : named(f.type);
      const keys = window.CM.isObjectType(record) ? Object.values(record.getFields()) : [];
      const example = list
        ? { query: `{\n  ${f.name}(first: 10) {\n    nodes ${selection(record, 2)}\n    pageInfo { hasNextPage endCursor }\n  }\n}\n`, vars: "{}" }
        : f.args.some((a) => a.name === "id") && window.CM.isObjectType(record)
          ? { query: `query One($id: ID!) {\n  ${f.name}(id: $id) ${selection(record, 1)}\n}\n`, vars: '{\n  "id": ""\n}' }
          : { query: `{\n  ${f.name}\n}\n`, vars: "{}" };
      return el("details", { class: "gq-type", "data-type": record.name, "data-field": f.name },
        el("summary", {}, el("code", {}, f.name), " ", el("span", { class: "muted small" }, typeLabel(f.type))),
        f.description ? el("p", { class: "muted small" }, f.description) : null,
        el("button", { class: "btn small", type: "button", onclick: () => use(example) }, "Use as query"),
        f.args.length ? el("ul", { class: "gq-args", "aria-label": "Arguments" },
          f.args.map((a) => el("li", {}, el("code", {}, a.name), ": ", el("span", { class: "muted" }, typeLabel(a.type)), a.description ? el("span", { class: "muted small" }, " ", a.description) : null))) : null,
        keys.length ? el("ul", { class: "gq-keys", "aria-label": "Keys" },
          keys.map((k) => el("li", { "data-key": k.name }, el("code", {}, k.name), ": ", el("span", { class: "muted" }, typeLabel(k.type)), k.description ? el("span", { class: "muted small" }, " ", k.description) : null))) : null);
    }));
}

/** Opens the schema list at a type (and its key `field`), from Ctrl+click in the query. */
function reveal(box, type, field) {
  if (!type) return;
  const name = String(type).replace(/[[\]!]/g, "");
  const node = [...box.querySelectorAll(".gq-type")].find((d) => d.dataset.type === name || d.dataset.field === field);
  if (!node) return;
  node.open = true;
  const item = field ? [...node.querySelectorAll("li[data-key]")].find((li) => li.dataset.key === field) : null;
  for (const li of box.querySelectorAll(".gq-found")) li.classList.remove("gq-found");
  if (item) item.classList.add("gq-found");
  (item || node).scrollIntoView({ block: "nearest" });
}

export { render, leave };
