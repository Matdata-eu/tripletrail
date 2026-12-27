// The Import page (#20): drop a file, see it as Facade-X triples, edit the drafted CONSTRUCT,
// preview what it makes, and add that to the dataset, or to a graph of its own (#2209). Plain JavaScript like app.js, which
// calls TripleTrailImport.render(ui, args).
//
// /$/ui/import/{dataset}   the dataset the file goes into
//
// The file is kept in the server's memory for an hour (`POST /{ds}/import`), never written to
// disk, and only someone who may write to the dataset can send one. The mapping may read only
// that file (`location=upload:NAME`). "Download query" saves it as a lift query that reads the
// file by its name, for `tripletrail lift`.
"use strict";

window.TripleTrailImport = (function () {
  const UI = "/$/ui/";
  const TOKEN_KEY = "tripletrail-admin-token";
  let ui = null;
  let ds = null;
  let upload = null; // the server's answer to the upload: { id, name, bytes, options, tree, triples, truncated, namespace, kinds, schema, query }, with the file
  let queue = []; // files "Add data" handed over, still to lift
  let queueFor = null; // the dataset they go into
  const maxBytes = {}; // per dataset, the largest file the import takes
  const schemaTools = {}; // per dataset, whether the server runs the schema tools (#276)
  /** The most of a file too large to import that a draft is made from: its first lines. */
  const SAMPLE = 1 << 20;
  const page = () => document.getElementById("page-import");
  const el = (...a) => ui.el(...a);
  const $ = (id) => document.getElementById(id);
  // replaceChildren writes a null or false child as text (#801): left out here, as `el` does.
  const fill = (node, ...children) => node.replaceChildren(...children.flat().filter((c) => c != null && c !== false));
  const base = () => "/" + encodeURIComponent(ds) + "/import";

  /** A request with the admin token, answered as text; errors as ApiError like ui.api. */
  async function send(method, path, body, accept) {
    const headers = { "X-TripleTrail-Client": "ui" };
    const token = ui.store.get(TOKEN_KEY);
    if (token) headers.Authorization = "Bearer " + token;
    if (accept) headers.Accept = accept;
    if (typeof body === "string") headers["Content-Type"] = "application/sparql-query";
    const r = await fetch(path, { method, headers, body });
    const text = await r.text();
    if (!r.ok) {
      if (r.status === 401) ui.openToken("Importing needs a token that may write to the dataset.");
      throw new ui.ApiError(r.status, text.trim() || r.statusText);
    }
    return text;
  }

  async function render(shared, args) {
    ui = shared;
    const root = page();
    let datasets = [];
    try {
      datasets = (await ui.api("GET", "/$/datasets")).datasets.map((d) => d.name).filter((n) => !n.startsWith("$"));
    } catch (e) { ui.fail(e); }
    let want = args[0] ? decodeURIComponent(args[0]) : null;
    if (ui.unknownDataset(want, datasets)) return;
    if (!want || !datasets.includes(want)) want = ds && datasets.includes(ds) ? ds : ui.preferred(datasets);
    if (!want) { fill(root, el("p", { class: "muted loading" }, "No dataset to import into yet.")); return; }
    if (queue.length && queueFor && datasets.includes(queueFor)) want = queueFor;
    if (want !== ds) forget();
    ds = want;
    if (decodeURIComponent((window.ttPath?.() ?? location.pathname).split("/")[4] || "") !== ds) {
      history.replaceState(null, "", UI + "import/" + encodeURIComponent(ds));
    }
    const select = el("select", { "aria-label": "Dataset", onchange: (e) => ui.go("import/" + encodeURIComponent(e.target.value)) },
      datasets.map((d) => el("option", { value: d, selected: d === ds }, d)));
    const file = el("input", { type: "file", id: "imp-file", "aria-label": "File to import", onchange: (e) => { if (e.target.files[0]) read(e.target.files[0]); } });
    const drop = el("label", { class: "imp-drop card", for: "imp-file" },
      el("strong", {}, "Drop a file here, or choose one"),
      el("span", { class: "muted small" }, "CSV, JSON, GeoJSON, XML, YAML, Excel, HTML, Markdown, a shapefile in a zip, or an archive. It stays in the server's memory for an hour."),
      file);
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => {
      e.preventDefault(); drop.classList.remove("over");
      if (e.dataTransfer.files[0]) read(e.dataTransfer.files[0]);
    });
    fill(root,
      el("div", { class: "query-bar" }, el("label", {}, "Dataset ", select), el("span", { class: "grow" }),
        el("span", { class: "muted small" }, "Turn a file into RDF with a query, and add it to the dataset.")),
      drop,
      el("div", { id: "imp-work" }));
    if (queue.length && queueFor === ds) read(queue.shift());
    else if (upload) show();
  }

  /** Files "Add data" hands over: the page lifts them one after the other. */
  function take(name, files) {
    queueFor = name;
    queue = [...files];
  }

  async function limit() {
    if (maxBytes[ds] == null) {
      try {
        const info = JSON.parse(await send("GET", base()));
        maxBytes[ds] = info.maxBytes;
        schemaTools[ds] = !!info.schemaTools;
      } catch { maxBytes[ds] = Infinity; }
    }
    return maxBytes[ds];
  }

  /** Sends `f` to the server and shows its draft; `entry` names the file to read in an archive. */
  async function read(f, entry) {
    forget();
    const work = $("imp-work");
    fill(work, el("p", { class: "muted loading" }, "Reading " + f.name + "…"));
    // The server takes names of letters, digits, '.', '-' and '_'.
    const name = f.name.replace(/[^A-Za-z0-9._-]/g, "_").replace(/^\.+/, "") || "upload";
    const max = await limit();
    let body = f, sample = false;
    if (f.size > max) {
      // Too large to keep in memory: a file of lines is drafted from its first ones, to save
      // or download the query and lift the whole file with tripletrail lift or a pipeline.
      if (!/\.(csv|tsv|txt|jsonl|ndjson)$/i.test(f.name)) {
        fill(work, el("div", { class: "card imp-card" },
          el("p", { class: "error" }, `${f.name} is ${ui.fmtBytes(f.size)}, more than the ${ui.fmtBytes(max)} the import keeps in memory.`),
          el("p", {}, "Lift it with ", el("code", {}, "tripletrail lift"), " or a ", el("code", {}, "lift"),
            " step of a Workbench pipeline instead (see the guide, chapter 7), or start the server with a larger ",
            el("code", {}, "--max-body"), "."),
          next()));
        return;
      }
      // Bytes, not text: the file may not be in UTF-8.
      const head = new Uint8Array(await f.slice(0, Math.min(SAMPLE, max)).arrayBuffer());
      body = new Blob([head.subarray(0, head.lastIndexOf(10) + 1)]);
      sample = true;
    }
    try {
      upload = JSON.parse(await send("POST", base() + "?name=" + encodeURIComponent(name) + (entry ? "&file=" + encodeURIComponent(entry) : ""), body));
    } catch (e) {
      fill(work, el("p", { class: "error" }, e.message), next());
      return;
    }
    // `entry`: what is read in an archive.
    Object.assign(upload, { entry: upload.file, file: f, sample, body });
    show();
  }

  /** What separates a CSV file's cells: the option's value, and its name on the page. */
  const SEPARATORS = [["%2C", "comma"], [";", "semicolon"], ["%09", "tab"], ["%7C", "vertical bar"]];
  /** The separator the file is read with: its option, else the one its name says. */
  const separatorOf = (u) => {
    const d = u.options.split(",").find((o) => o.startsWith("csv.delimiter="));
    return d ? d.slice("csv.delimiter=".length) : /\.tsv$/i.test(u.name) ? "%09" : "%2C";
  };

  /** The separator of a CSV file, which the server found in its header (#1733), to change. */
  function separator() {
    if (!/\.(csv|tsv)$/i.test(upload.name)) return null;
    const now = separatorOf(upload);
    return el("label", { class: "small" }, "Cells separated by ",
      el("select", { id: "imp-separator", title: "Another separator reads the file again and drafts a new query", onchange: (e) => reseparate(e.target.value) },
        SEPARATORS.map(([v, name]) => el("option", { value: v, selected: v === now }, name))));
  }

  /** The options of the upload, without those whose names start with one of `names`. */
  const optionsWithout = (u, ...names) => u.options.split(",").filter((o) => o && !names.some((n) => o.startsWith(n)));

  /** Reads the file again with the cells separated by `value`: its coordinates are looked for anew. */
  const reseparate = (value) =>
    reread([...optionsWithout(upload, "csv.delimiter=", "geo."), "csv.delimiter=" + value], "&geometry=guess", "imp-separator", separatorOf);

  /** The decimal sign of a CSV file's numbers, which the server found in them (#2100), to change. */
  function decimalSign() {
    if (!upload.decimal) return null;
    return el("label", { class: "small" }, "Decimal sign ",
      el("select", { id: "imp-decimal", title: "The other sign reads the file again and drafts a new query",
        onchange: (e) => reread(optionsWithout(upload), "&decimal=" + e.target.value, "imp-decimal", (u) => u.decimal) },
        [["point", "point"], ["comma", "comma"]].map(([v, name]) => el("option", { value: v, selected: v === upload.decimal }, name))));
  }
  /** The decimal sign as it is, for a file that is read again for another reason. */
  const sameDecimal = () => (upload.decimal ? "&decimal=" + upload.decimal : "");

  /** The encoding a CSV file is read in: its option, else UTF-8. */
  const encodingOf = (u) => (optionsWithout(u).some((o) => /^charset=(?!utf-?8$)/i.test(o)) ? "windows-1252" : "utf-8");

  /** The encoding of a CSV file, which the server found (#2051), to change. */
  function encoding() {
    if (!/\.(csv|tsv)$/i.test(upload.name)) return null;
    const now = encodingOf(upload);
    return el("label", { class: "small" }, "Text in ",
      el("select", { id: "imp-encoding", title: "Another encoding reads the file again and drafts a new query",
        onchange: (e) => reread([...optionsWithout(upload, "charset=", "geo."), ...(e.target.value === "utf-8" ? [] : ["charset=" + e.target.value])], "&geometry=guess" + sameDecimal(), "imp-encoding", encodingOf) },
        [["utf-8", "UTF-8"], ["windows-1252", "Windows-1252 (Latin-1)"]].map(([v, name]) => el("option", { value: v, selected: v === now }, name))));
  }

  /** The coordinate system the page's field names: a code alone is an EPSG code. EPSG:4326
   *  and 4258 (ETRS89) are longitude and latitude here, as X and Y are: their own order is the
   *  other. */
  function crsOption(text) {
    const s = text.trim().replace(/\s+/g, "");
    const code = (s.match(/^(?:epsg:+)?(\d+)$/i) || [])[1];
    return code === "4326" || code === "4258" ? "CRS84" : code ? "EPSG:" + code : s;
  }
  const crsOf = (u) => (u.options.split(",").find((o) => o.startsWith("geo.crs=")) || "").slice("geo.crs=".length);

  /** The options that read the geometries in the coordinate system `crs`, "" for the file's own. */
  function crsOptions(u, crs) {
    const c = u.coordinates;
    if (!c) return [...optionsWithout(u, "geo.crs="), ...(crs ? ["geo.crs=" + crs] : [])];
    // The coordinates of a CSV file, unless nothing says what they are in.
    return [...optionsWithout(u, "geo."), ...(crs || !c.needsCrs ? [c.options] : []), ...(crs ? ["geo.crs=" + crs] : [])];
  }

  /** The field for the coordinate system, for a file with coordinates (#1761). */
  function crsField(u) {
    const c = u.coordinates;
    if (!c && !(u.kinds || []).some((k) => k.geometry)) return null;
    const ask = c?.needsCrs && !crsOf(u);
    return el("div", { class: "sb-actions" },
      el("label", {}, "Coordinate system ",
        el("input", { id: "imp-crs", type: "text", size: 24, value: crsOf(u), placeholder: ask ? "EPSG:31370" : c ? "WGS 84" : "as the file says",
          "aria-describedby": "imp-crs-hint", onchange: (e) => reread(crsOptions(upload, crsOption(e.target.value)), sameDecimal(), "imp-crs", crsOf) })),
      el("span", { class: ask ? "small" : "muted small", id: "imp-crs-hint" },
        ask ? `${c.columns.join(" and ")} ${c.columns.length > 1 ? "hold" : "holds"} coordinates that are not degrees: give their EPSG code to make geometries of them.`
          : c ? `The geometries come from ${c.columns.join(" and ")}. Give an EPSG code if they are not longitude and latitude.`
            : "An EPSG code, when the file does not say it or is wrong."));
  }

  /** Reads the file again with `list` as its options; the draft is made anew. The field `id` had
   *  the value `value(upload)`, and has it again when the file cannot be read so. */
  async function reread(list, more, id, value) {
    const was = upload;
    const options = list.join(",");
    status("Reading…");
    try {
      const u = JSON.parse(await send("POST", base() + "?name=" + encodeURIComponent(was.name) + "&options=" + encodeURIComponent(options)
        + more + "&namespace=" + encodeURIComponent($("imp-ns").value.trim()) + (was.entry ? "&file=" + encodeURIComponent(was.entry) : ""), was.body));
      if (upload !== was) { send("DELETE", base() + "/" + u.id).catch(() => { /* gone already */ }); return; }
      forget();
      upload = Object.assign(u, { entry: u.file, file: was.file, sample: was.sample, body: was.body });
      show();
      $(id)?.focus();
    } catch (e) {
      if (upload !== was) return;
      $(id).value = value(was);
      status("");
      fail(e);
    }
  }

  /** "Next file: NAME" while handed-over files wait, else nothing. */
  function next() {
    if (!queue.length) return null;
    return el("p", {}, el("button", { class: "btn", type: "button", id: "imp-next", onclick: () => read(queue.shift()) },
      "Next file: " + queue[0].name), queue.length > 1 ? el("span", { class: "muted small" }, ` and ${queue.length - 1} more`) : null);
  }

  /** The column the draft takes a kind's IRIs from, "" for none. */
  const keyOf = (k) => (k.columns.includes(k.key) ? k.key : "");

  /** The kinds of records the draft found, each with the column its IRIs come from. */
  function kinds() {
    const u = upload;
    return el("div", { class: "imp-kinds", id: "imp-kinds" }, (u.kinds || []).map((k) =>
      el("label", { title: k.class },
        el("span", {}, el("strong", {}, k.class.slice(u.namespace.length) || k.name), el("span", { class: "muted small" }, ` ${u.whole || k.records === "document" ? "" : "first "}${ui.fmtNum(k.sampled)} ${k.records}`)),
        el("select", { "data-kind": k.name, "data-drafted": keyOf(k), "aria-label": "IRIs of " + k.name, onchange: chosen },
          el("option", { value: "", selected: !keyOf(k) }, k.records === "rows" ? "IRIs from the row number" : k.records === "features" ? "IRIs from the place in the file" : k.records === "document" ? "One IRI" : "Blank nodes"),
          k.columns.map((c) => el("option", { value: c, selected: c === keyOf(k) }, "IRIs from " + c))),
        // Values that don't fit the type of their column (#1759).
        (k.kept || []).map((v) => el("span", { class: "muted small imp-kept" },
          `${v.column}: ${ui.fmtNum(v.values)} ${v.values === 1 ? "value is" : "values are"} no ${v.datatype} and ${v.values === 1 ? "stays" : "stay"} text`)))));
  }

  /** What the draft does not keep, and what the reader says of the file. */
  const warnings = () => el("div", { id: "imp-warnings" }, (upload.warnings || []).map((w) => el("p", { class: "error" }, w)));

  let drafting = null; // the draft being made, which Preview and "Add to the dataset" wait for
  let drafted = ""; // the query as it was drafted, in the editor
  const setQuery = (q) => { $("imp-query").value = q; drafted = $("imp-query").value; };
  const keySelects = () => [...document.querySelectorAll("#imp-kinds select")];
  /** Whether the page has a namespace or key column that the query was not drafted with. */
  const notInQuery = () => $("imp-ns").value.trim() !== upload.namespace || keySelects().some((s) => s.value !== s.dataset.drafted);

  /** Another namespace or key column (#2414): a new draft, but edits in the query are the
   *  user's, who then chooses. */
  function chosen() {
    if (!notInQuery()) { $("imp-choice").replaceChildren(); return; }
    if (query() === drafted) { redraft(); return; }
    fill($("imp-choice"), el("p", {},
      "You edited the query, and this choice is not in it. ",
      el("button", { class: "btn small", type: "button", id: "imp-choice-draft", onclick: redraft }, "Draft again without my edits"), " ",
      el("button", { class: "btn small", type: "button", id: "imp-choice-keep", onclick: keep }, "Keep my query")));
  }

  /** The namespace and key columns as the query was drafted with. */
  function keep() {
    $("imp-ns").value = upload.namespace;
    for (const s of keySelects()) s.value = s.dataset.drafted;
    $("imp-choice").replaceChildren();
  }

  /** Whether the query on the page is what its choices say, once a draft that is being made is
   *  there. If not, it says what to do. */
  async function settled() {
    const was = upload;
    await drafting;
    if (!was || upload !== was) return false;
    if (notInQuery() && query() === drafted) {
      await redraft();
      return upload === was && !notInQuery(); // else it says why there is no draft
    }
    if (!notInQuery()) return true;
    chosen();
    ui.toast("Choose first: draft again, or keep your query.", "bad");
    $("imp-choice").scrollIntoView({ block: "center" });
    return false;
  }

  /** The draft again, with the namespace and key columns on the page. */
  function redraft() {
    const mine = (async () => {
      await drafting; // one at a time: the last has what the page says
      const was = upload;
      if (!was || !$("imp-ns")) return;
      const choices = () => JSON.stringify({ namespace: $("imp-ns").value.trim(),
        keys: Object.fromEntries(keySelects().map((s) => [s.dataset.kind, s.value || null])) });
      const [asked, text] = [choices(), query()];
      status("Drafting…");
      try {
        const d = JSON.parse(await send("POST", base() + "/" + was.id + "/draft", new Blob([asked], { type: "application/json" })));
        if (upload !== was) return;
        // Something was chosen or typed meanwhile, which this draft does not have.
        if (choices() !== asked) { status(""); return; }
        if (query() !== text) { status(""); chosen(); return; }
        const focused = document.activeElement?.dataset?.kind;
        Object.assign(upload, d);
        setQuery(d.query);
        $("imp-ns").value = d.namespace;
        $("imp-kinds").replaceWith(kinds());
        $("imp-warnings").replaceWith(warnings());
        $("imp-choice").replaceChildren();
        if (focused != null) keySelects().find((s) => s.dataset.kind === focused)?.focus();
        status("");
      } catch (e) { if (upload === was) { status(""); fail(e); } }
    })();
    drafting = mine;
    return mine;
  }

  /** The schema tools' names, by the kind the server gives. */
  const TOOLS = { xsd: ["an XML Schema", "xsd2rdf"], jsonschema: ["a JSON Schema", "jsonschema2rdf"], openapi: ["an OpenAPI document", "openapi2rdf"], asn1: ["an ASN.1 module", "asn2rdf"] };

  /** A file that is a schema: its ontology, shapes and code lists, made by the schema tool. */
  function schemaCard(u) {
    const [what, tool] = TOOLS[u.schemaTool] || ["a schema", "the schema tool"];
    const out = el("div", { id: "imp-schema-made" });
    const make = async (write) => {
      fill(out, el("p", { class: "muted small" }, write ? "Adding…" : `Running ${tool}…`));
      try {
        const m = JSON.parse(await send("POST", base() + "/" + encodeURIComponent(u.id) + "/schema",
          JSON.stringify({ kind: u.schemaTool, namespace: ($("imp-ns") || {}).value || u.namespace, write })));
        const c = m.counts;
        fill(out,
          el("p", {}, `${ui.fmtNum(c.ontology)} ontology, ${ui.fmtNum(c.shapes)} shape, ${ui.fmtNum(c.skos)} SKOS (${m.schemes.length} concept schemes) and ${ui.fmtNum(c.provenance)} provenance triples.`),
          m.warnings.length ? el("details", {}, el("summary", {}, `${m.warnings.length} warnings`), el("ul", {}, ...m.warnings.map((w) => el("li", {}, w)))) : null,
          m.graphs
            ? el("p", { id: "imp-schema-graphs" }, "Written to ", ...m.graphs.flatMap((g, i) => [i ? ", " : "", el("code", {}, g)]), ".")
            : el("div", { class: "sb-actions" },
              el("button", { class: "btn primary", type: "button", id: "imp-schema-write", onclick: () => make(true) }, "Add to the dataset"),
              el("span", { class: "muted small" }, "Into the source's schema graphs, replacing what they held.")),
          el("details", {}, el("summary", {}, "The shapes"), el("pre", { class: "imp-tree" }, m.shapes)));
      } catch (e) { fill(out, el("p", { class: "error" }, e.message || String(e))); }
    };
    return el("div", { class: "card imp-card", id: "imp-schema-card" },
      el("div", { class: "toolbar" }, el("h2", {}, "Schema to RDF"), el("span", { class: "grow" }),
        el("span", { class: "muted small" }, `The file is ${what}.`)),
      schemaTools[ds]
        ? el("div", { class: "sb-actions" },
          el("button", { class: "btn", type: "button", id: "imp-schema-make", onclick: () => make(false) }, "Make OWL, SHACL and SKOS"),
          el("span", { class: "muted small" }, `An ontology, shapes and code lists, made by ${tool} on the server.`))
        : el("p", { class: "muted small" }, `The server can make an ontology, shapes and code lists of it when it is started with --schema-tools and ${tool} is installed (pip install ${tool}). Or run tripletrail schema ${u.schemaTool} with the file.`),
      out);
  }

  /** The name of what is read, without its extension: the file's, or that of the one in the zip. */
  const stem = () => (upload.entry || upload.name).split("/").pop().replace(/\.[^.]*$/, "").replace(/[^A-Za-z0-9._-]/g, "_");

  /** What is read of a zipped shapefile, with a choice when the zip holds more than one. */
  function shapefile(u) {
    if (!u.entry) return null;
    if (u.shapefiles.length < 2) return el("p", { class: "muted small", id: "imp-shp" }, "Reads the shapefile " + u.entry + ".");
    return el("p", { class: "small", id: "imp-shp" },
      el("label", {}, `Shapefile, of the ${u.shapefiles.length} in the file `,
        el("select", { onchange: (e) => read(u.file, e.target.value) },
          u.shapefiles.map((s) => el("option", { value: s, selected: s === u.entry }, s)))));
  }

  function show() {
    const u = upload;
    const graph = "urn:import:" + stem();
    // The pages show the default graph (#2209), unless the server reads all graphs as one.
    const whole = !u.namedGraphs && !u.unionDefaultGraph;
    const schemaNames = { xsd: "an XML Schema", "json-schema": "a JSON Schema", openapi: "an OpenAPI document" };
    fill($("imp-work"),
      el("div", { class: "card imp-card" },
        el("div", { class: "toolbar" }, el("h2", {}, u.name),
          el("span", { class: "muted small" }, ui.fmtBytes(u.bytes) + " · " + ui.fmtNum(u.triples) + (u.truncated ? "+" : "") + " triples as Facade-X" + (u.options ? " · " + u.options : "")),
          separator(),
          encoding(),
          decimalSign(),
          el("span", { class: "grow" }),
          el("button", { class: "btn small", type: "button", onclick: () => { forget(); fill($("imp-work")); } }, "Forget the file")),
        u.sample ? el("p", { class: "error", id: "imp-sample" }, `${u.file.name} is ${ui.fmtBytes(u.file.size)}, more than the import keeps in memory: the query is drafted from its first ${ui.fmtBytes(u.bytes)}. Save it as a lift query or download it, and lift the whole file with tripletrail lift or a pipeline.`) : null,
        shapefile(u),
        warnings(),
        u.schema ? el("p", { class: "muted small", id: "imp-schema" }, `The file names ${schemaNames[u.schema.kind] || "a schema"}` + (u.schema.location ? ": " + u.schema.location : "") + ". Generating an ontology and shapes from it is a step of its own (schema to RDF).") : null,
        el("details", { open: true }, el("summary", {}, "The file as triples" + (u.truncated ? " (the first ones)" : "")),
          el("pre", { class: "imp-tree", id: "imp-tree" }, u.tree))),
      u.schemaTool ? schemaCard(u) : null,
      el("div", { class: "card imp-card" },
        el("div", { class: "toolbar" }, el("h2", {}, "In its own vocabulary"), el("span", { class: "grow" }),
          el("span", { class: "muted small" }, "A class per kind of record and a property per key, under the source's namespace.")),
        el("div", { class: "sb-actions" },
          el("label", {}, "Namespace ", el("input", { id: "imp-ns", type: "text", size: 50, value: u.namespace, "aria-label": "Source namespace", onchange: chosen })),
          el("button", { class: "btn", type: "button", id: "imp-redraft", onclick: redraft }, "Draft again")),
        crsField(u),
        kinds(),
        el("div", { id: "imp-choice", role: "status" })),
      el("div", { class: "card imp-card" },
        el("div", { class: "toolbar" }, el("h2", {}, "The query"), el("span", { class: "grow" }),
          el("span", { class: "muted small" }, "The draft lifts every key as the file has it; the uplift interprets it later.")),
        el("textarea", { class: "imp-query", id: "imp-query", rows: 18, spellcheck: "false", "aria-label": "The CONSTRUCT query" }),
        el("div", { class: "sb-actions" },
          el("button", { class: "btn", type: "button", onclick: preview }, "Preview"),
          el("label", {}, "Into ", el("select", { id: "imp-into", onchange: into },
            el("option", { value: "default", selected: whole }, "the whole dataset (default graph)"),
            el("option", { value: "graph", selected: !whole }, "a graph of its own"))),
          el("input", { id: "imp-graph", type: "text", size: 40, value: graph, "aria-label": "Graph IRI" }),
          el("button", { class: "btn primary", type: "button", id: "imp-run", onclick: run, disabled: u.sample, title: u.sample ? "Only a part of the file is here" : null }),
          el("button", { class: "btn", type: "button", id: "imp-save", onclick: saveLift, title: "Write the query, and the file, into a Workbench workspace with a lift step in its pipeline" }, "Save as lift query"),
          el("button", { class: "btn", type: "button", onclick: download, title: "Save the query to run with tripletrail lift, reading the file by its name" }, "Download query"),
          el("span", { class: "muted small", id: "imp-status", role: "status" })),
        el("p", { class: "muted small", id: "imp-into-note" }),
        el("details", { class: "imp-ai", id: "imp-ai" }, el("summary", {}, "Draft with AI"),
          el("p", { class: "muted small" }, "Your AI service writes the query from a sample of the file and the dataset's shapes, and checks it by previewing it on the file. The sample and the shapes go from this browser to that service, with your key."),
          el("div", { class: "sb-actions" },
            el("input", { id: "imp-ai-ask", type: "text", size: 60, placeholder: "What should it become? (optional, e.g. one station per row, with its name and position)", "aria-label": "What the query should make" }),
            el("button", { class: "btn", type: "button", id: "imp-ai-go", onclick: draft }, "Draft"),
            el("button", { class: "btn", type: "button", id: "imp-ai-back", hidden: true, onclick: back }, "Back to the previous query")),
          el("div", { class: "muted small", id: "imp-ai-log", role: "status" }))),
      el("div", { class: "card imp-card", id: "imp-out", hidden: true }));
    setQuery(u.query);
    into();
  }

  /** The graph to add to: `default`, or the IRI typed. */
  const target = () => ($("imp-into").value === "default" ? "default" : $("imp-graph").value.trim());

  /** Shows what the chosen target means. */
  function into() {
    const whole = $("imp-into").value === "default";
    $("imp-graph").hidden = whole;
    $("imp-run").textContent = whole ? "Add to the dataset" : "Add to the graph";
    $("imp-into-note").textContent = whole ? "Its records are on the Records, Search, Explore and Map pages, together with what the dataset has."
      : "A graph of its own can be replaced or removed later."
        + (upload.unionDefaultGraph ? "" : " Records, Search, Explore and Map show the default graph, so its records are not there.");
  }

  const query = () => $("imp-query").value;
  const status = (t) => { $("imp-status").textContent = t; };

  async function preview() {
    if (!await settled()) return;
    status("Running…");
    const out = $("imp-out");
    try {
      const nt = await send("POST", base() + "/" + upload.id + "/preview", query(), "application/n-triples");
      const lines = nt.split("\n").filter(Boolean);
      fill(out, el("h2", {}, "Preview: " + ui.fmtNum(lines.length) + " triples, nothing written"),
        el("pre", { class: "imp-tree" }, lines.slice(0, 500).join("\n") + (lines.length > 500 ? "\n…" : "")));
      out.hidden = false;
      status("");
    } catch (e) { status(""); fail(e); }
  }

  async function run() {
    if (!await settled()) return;
    const graph = target(), whole = graph === "default";
    if (!whole && !/^[a-z][a-z0-9+.-]*:\S+$/i.test(graph)) { ui.toast("The graph needs an IRI, such as urn:import:stations.", "bad"); return; }
    const button = $("imp-run"), of = upload.id, text = query();
    button.disabled = true;
    try {
      // A file imported before (#2416): adding would leave the old values beside the new ones.
      status("Comparing with what is there…");
      const found = JSON.parse(await send("POST", base() + "/" + of + "/compare?graph=" + encodeURIComponent(graph), text));
      if (!upload || upload.id !== of) return;
      if (found.differing || found.unnamed || !found.complete) { status(""); ask(found, graph, text); } else await write(graph, text, false, found);
    } catch (e) { status(""); fail(e); } finally { button.disabled = false; }
  }

  const count = (n, one, many) => ui.fmtNum(n) + " " + (n === 1 ? one : many);

  /** Asks what to do with the values that differ from those that are there. */
  function ask(found, graph, text) {
    const whole = graph === "default", where = whole ? "the dataset" : "the graph";
    const least = found.complete ? "" : "At least ";
    const said = [];
    if (!found.complete) said.push("The file is long, so only its first part was compared. ");
    const records = count(found.existing, "record of the file is", "records of the file are");
    said.push(found.existing || found.complete ? least + records + " in " + where + " already. " : "No record of that part is in " + where + " yet. ");
    if (found.differing) said.push(least + count(found.differing, "value differs", "values differ") + " from what is there. ");
    if (found.unnamed) said.push(least + count(found.unnamed, "property leads", "properties lead") + " to a nested record without an id, which can't be compared. ");
    const go = (replace) => async (e) => {
      for (const b of e.target.parentNode.querySelectorAll("button")) b.disabled = true;
      try { await write(graph, text, replace, null); } catch (err) { status(""); fail(err); }
    };
    const out = $("imp-out");
    fill(out,
      el("h2", { tabindex: "-1" }, found.existing || found.differing ? "Some of these records are there already" : "Not all of the file was compared"),
      el("p", { id: "imp-found" }, said),
      el("ul", {},
        el("li", {}, el("b", {}, "Add"), " keeps the values that are there and puts the file's beside them, so a changed property has two values."),
        found.replaces ? el("li", {}, el("b", {}, "Replace the values"), " removes them first, for the records and properties in the file. Records and properties that the file does not have stay as they are.") : null),
      el("div", { class: "sb-actions" },
        el("button", { class: "btn primary", type: "button", id: "imp-add", onclick: go(false) }, "Add"),
        found.replaces ? el("button", { class: "btn", type: "button", id: "imp-replace", onclick: go(true) }, "Replace the values") : null,
        el("button", { class: "btn", type: "button", onclick: () => { out.hidden = true; $("imp-run").focus(); } }, "Cancel")));
    out.hidden = false;
    out.querySelector("h2").focus();
  }

  /** Writes the file into `graph`. `found`: what was there already, when that is worth a line. */
  async function write(graph, text, replace, found) {
    const whole = graph === "default";
    status(replace ? "Replacing…" : "Adding…");
    const r = JSON.parse(await send("POST", base() + "/" + upload.id + "/run?graph=" + encodeURIComponent(graph) + (replace ? "&replace=true" : ""), text));
    status("");
    const out = $("imp-out");
    const added = (replace ? "Values replaced in " : "Added to ") + (whole ? "the dataset" : r.graph);
    fill(out, el("h2", {}, added),
      el("p", {}, (whole ? "The dataset had " : "The graph had ") + ui.fmtNum(r.before) + " triples and now has " + ui.fmtNum(r.after) + ". ",
        found && found.existing ? count(found.existing, "record of the file was", "records of the file were") + " there already, with no other values. " : null,
        el("a", { href: UI + "query/" + encodeURIComponent(ds) + "?query=" + encodeURIComponent(whole ? "SELECT * WHERE { ?s ?p ?o } LIMIT 100" : "SELECT * WHERE { GRAPH <" + r.graph + "> { ?s ?p ?o } } LIMIT 100") }, "Look at it"),
        whole ? [", or see its ", el("a", { href: UI + "records/" + encodeURIComponent(ds), "data-route": "" }, "records"), "."] : null),
      next());
    out.hidden = false;
    ui.toast(added);
  }

  function fail(e) {
    if (e.status === 404) { upload = null; fill($("imp-work"), el("p", { class: "error" }, e.message + ". Drop the file again.")); return; }
    const out = $("imp-out");
    // Refused for the shapes (#1662): the query stays in the editor, to repair and run again.
    const refused = window.TripleTrailKit.refusal(e.message);
    fill(out, refused ? window.TripleTrailKit.refusalBox(refused) : el("p", { class: "error" }, e.message));
    out.hidden = false;
  }

  // "Draft with AI" (#20): the model writes the CONSTRUCT from a sample of the file and the
  // dataset's shapes, previewing it on the file until it runs, through the user's own AI
  // service (ai.js). It writes nothing: the query lands in the editor, and the previous one
  // stays a click away.
  const SH = "http://www.w3.org/ns/shacl#";
  const SYSTEM = `You write a SPARQL CONSTRUCT query that turns an uploaded file into RDF for a TripleTrail dataset.
- The file is read through Facade-X: the draft query's SERVICE <x-sparql-anything:...> clause reads it (location=upload:NAME). Keep that clause and its options as they are; change only the CONSTRUCT template and the patterns and BINDs inside the WHERE.
- In Facade-X a file is a tree: fx:root is the document, containers are blank nodes, rdf:_1, rdf:_2... are positions (rows of a CSV, items of a list), and xyz: properties are the keys (CSV column names, JSON keys) with literal values. The sample shows the file's own triples.
- Use the classes and properties of the dataset's shapes (get_shapes; with a class IRI, one class's node shape) where they fit, with their datatypes. Make IRIs for the things from a key's value with BIND(IRI(CONCAT(...)) AS ?x), never blank nodes for things that have an id. Never invent prefixes you do not declare.
- Check the query with preview, which runs it on the whole file and answers how many triples it makes and the first ones, or the error. Fix what it reports and check again.
- Answer with the whole query, with all its prefixes, in one fenced block (\`\`\`sparql), then one or two sentences on what it makes. Answer in the user's language.`;
  let previous = null, aiAbort = null;

  async function draft() {
    const AI = window.TripleTrailAI;
    const c = AI && AI.connection();
    const log = $("imp-ai-log");
    if (!c) {
      fill(log, "Set up an AI service first: ", el("a", { href: UI + "workbench", "data-route": "" }, "Workbench, AI tab, “Key and model…”"), ".");
      return;
    }
    if (aiAbort) { aiAbort.abort(); return; }
    const go = $("imp-ai-go");
    const u = upload;
    const tools = [
      { name: "preview", description: "Runs a CONSTRUCT on the whole uploaded file, writing nothing. Answers how many triples it makes and the first 40, as N-Triples, or the error.",
        parameters: { type: "object", properties: { query: { type: "string", description: "The whole CONSTRUCT query" } }, required: ["query"] },
        run: async ({ query: q }) => {
          const lines = (await send("POST", base() + "/" + u.id + "/preview", String(q || ""), "application/n-triples")).split("\n").filter(Boolean);
          return lines.length + " triples" + (lines.length ? ":\n" + lines.slice(0, 40).join("\n") : ". The patterns match nothing in the file: compare them with the sample.");
        } },
      { name: "get_shapes", description: "The SHACL shapes of the dataset the file goes into, as Turtle: those its readers use now. 'class' (an IRI) keeps only that class's node shape and its property shapes.",
        parameters: { type: "object", properties: { class: { type: "string", description: "Optional class IRI" } } },
        run: async ({ class: cls }) => {
          const path = "/$/datasets/" + encodeURIComponent(ds) + "/shapes";
          if (!cls) return send("GET", path, null, "text/turtle");
          const iri = String(cls).replace(/[<>"\s]/g, "");
          return send("POST", path + "/sparql", `CONSTRUCT { ?s ?p ?o } WHERE { ?shape <${SH}targetClass> <${iri}> . { BIND(?shape AS ?s) ?s ?p ?o } UNION { ?shape <${SH}property> ?s . ?s ?p ?o } }`, "text/turtle");
        } },
    ];
    const ask = $("imp-ai-ask").value.trim();
    const messages = [
      { role: "system", content: SYSTEM },
      { role: "user", content: `File: ${u.name} (${u.bytes} bytes${u.options ? ", options " + u.options : ""}).\n\nIts Facade-X triples${u.truncated ? " (the first ones)" : ""}:\n${u.tree.slice(0, 12000)}\n\nThe query now:\n\`\`\`sparql\n${query()}\n\`\`\`\n\n${ask || "Map it to the dataset's classes and properties where they fit."}` },
    ];
    aiAbort = new AbortController();
    go.textContent = "Stop";
    log.className = "muted small";
    log.textContent = "Asking " + c.label + "…";
    try {
      const answer = await AI.converse(c, messages, tools, {
        signal: aiAbort.signal, maxSteps: 8,
        onStep: (kind, d) => { log.textContent = d.name === "preview" ? "Checking the query on the file…" : "Reading the dataset's shapes…"; },
      });
      const blocks = [...answer.matchAll(/```(?:sparql|rq)?\s*\n([\s\S]*?)```/g)].map((m) => m[1].trim());
      const found = blocks.reverse().find((b) => /\bCONSTRUCT\b/i.test(b));
      if (!found) { log.textContent = answer || "The model gave no query."; return; }
      previous = query();
      $("imp-query").value = found;
      $("imp-ai-back").hidden = false;
      log.textContent = answer.replace(/```[\s\S]*?```/g, "").trim();
      await preview();
    } catch (e) {
      if (e && e.name === "AbortError") { log.textContent = "Stopped."; return; }
      log.className = "error small";
      log.textContent = e.message;
    } finally {
      aiAbort = null;
      go.textContent = "Draft";
    }
  }

  function back() {
    if (previous === null) return;
    $("imp-query").value = previous;
    previous = null;
    $("imp-ai-back").hidden = true;
  }

  /** The query as a lift query: it reads the file at `path` (its name) instead of the upload. */
  function liftQuery(path) {
    return query().split("location=upload:" + upload.name).join("location=" + path)
      .split("from-archive=upload:" + upload.name).join("from-archive=" + path);
  }

  // "Save as lift query" (#275): the query goes into a Workbench workspace as lift/NAME.rq,
  // reading lift/FILE, the file beside it (when the workspace takes it: data/ is for RDF), and
  // a lift step into its pipeline.yaml, so a new version of the file is lifted the same way.
  const WS = "/$/workspaces";
  async function wsSend(method, path, body, type) {
    const headers = { "X-TripleTrail-Client": "ui" };
    const token = ui.store.get(TOKEN_KEY);
    if (token) headers.Authorization = "Bearer " + token;
    if (type) headers["Content-Type"] = type;
    const r = await fetch(path, { method, headers, body });
    const text = await r.text();
    if (!r.ok && !(method === "GET" && r.status === 404)) throw new ui.ApiError(r.status, text.trim() || r.statusText);
    return r.ok ? text : null;
  }

  /** `pipeline.yaml` with `step` (YAML lines) added at the end of its steps. */
  function withStep(yaml, step) {
    if (!yaml || !/^steps:/m.test(yaml)) return (yaml ? yaml.replace(/\n*$/, "\n") : "") + "steps:\n" + step;
    const lines = yaml.replace(/\n*$/, "").split("\n");
    const at = lines.findIndex((l) => /^steps:/.test(l));
    let end = lines.length;
    for (let i = at + 1; i < lines.length; i++) if (/^\S/.test(lines[i]) && !lines[i].startsWith("#")) { end = i; break; }
    lines.splice(end, 0, ...step.replace(/\n$/, "").split("\n"));
    return lines.join("\n") + "\n";
  }

  async function saveLift() {
    if (!await settled()) return;
    const out = $("imp-out");
    let list = [];
    try { list = JSON.parse(await wsSend("GET", WS) || "{}").workspaces || []; }
    catch (e) { fail(e); return; }
    const name = stem();
    const pick = el("select", { id: "imp-ws", "aria-label": "Workspace" },
      el("option", { value: "" }, "A new workspace: lift " + upload.name),
      list.map((w) => el("option", { value: w.id }, w.name || w.id)));
    fill(out, el("h2", {}, "Save as lift query"),
      el("p", { class: "muted small" }, `Writes lift/${name}.rq, reading lift/${upload.name}` + (upload.sample ? "" : ", the file beside it") + `, and a lift step into ${target() === "default" ? "the default graph" : "graph " + target()} in the workspace's pipeline.yaml.`),
      el("div", { class: "sb-actions" }, el("label", {}, "Workspace ", pick),
        el("button", { class: "btn primary", type: "button", id: "imp-ws-save", onclick: () => saveInto(pick.value, name) }, "Save")),
      el("p", { class: "small", id: "imp-ws-msg", role: "status" }));
    out.hidden = false;
  }

  async function saveInto(id, stem) {
    const msg = $("imp-ws-msg");
    const graph = target();
    msg.className = "small";
    msg.textContent = "Saving…";
    try {
      if (!id) {
        const made = JSON.parse(await wsSend("POST", WS, JSON.stringify({ name: "lift " + upload.name, lifetime: "saved" }), "application/json"));
        id = made.id;
      }
      const files = WS + "/" + encodeURIComponent(id) + "/files/";
      await wsSend("PUT", files + "lift/" + encodeURIComponent(stem) + ".rq", liftQuery("lift/" + upload.name), "application/sparql-query");
      let copied = false;
      if (!upload.sample) {
        try { await wsSend("PUT", files + "lift/" + encodeURIComponent(upload.name), upload.file, "application/octet-stream"); copied = true; }
        catch (e) { if (e.status !== 413 && e.status !== 507) throw e; }
      }
      const yaml = await wsSend("GET", files + "pipeline.yaml");
      const step = `  - name: lift ${upload.name}\n    lift: lift/${stem}.rq\n` + (/^[a-z][a-z0-9+.-]*:\S+$/i.test(graph) ? `    graph: ${graph}\n    clear: true\n` : "");
      if (!(yaml || "").includes(`lift: lift/${stem}.rq`)) await wsSend("PUT", files + "pipeline.yaml", withStep(yaml, step), "application/yaml");
      fill(msg, "Saved. ", copied ? "" : `Put ${upload.name} into the workspace's lift/ folder, where the query reads it. `,
        el("a", { href: UI + "workbench/" + encodeURIComponent(id), "data-route": "" }, "Open the workspace"));
    } catch (e) {
      msg.className = "error small";
      msg.textContent = e.status === 404 ? "Workspaces are turned off on this server (--no-workspaces)." : e.message;
    }
  }

  /** The query as a lift query: it reads the file by its name instead of the upload. */
  async function download() {
    if (!await settled()) return;
    const text = liftQuery(upload.name);
    const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "application/sparql-query" })), download: stem() + ".rq" });
    document.body.append(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  /** Tells the server to drop the file now rather than in an hour. */
  function forget() {
    previous = null;
    if (aiAbort) aiAbort.abort();
    if (!upload || !ds) { upload = null; return; }
    const path = base() + "/" + upload.id;
    upload = null;
    send("DELETE", path).catch(() => { /* gone already */ });
  }

  return { render, take };
})();
