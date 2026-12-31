// The access pages (#205): who may read and write each dataset, as sparql-guard policies kept
// in the dataset's Turtle policy file, through the access admin API (/$/access). Plain
// JavaScript like app.js, which calls TripleTrailAccess.render(ui, args).
//
// /$/ui/access             overview: datasets, keys, groups
// /$/ui/access/{dataset}   the graph access matrix of one dataset: rows are graphs, columns
//                          are policies (who), cells are none / read / write
"use strict";

window.TripleTrailAccess = (function () {
  const SG = "https://matdata.eu/ns/sparql-guard#";
  const ANYONE = SG + "Anyone";
  const SIGNED_IN = SG + "AuthenticatedAgent";
  const DEFAULT_GRAPH = "urn:x-arq:DefaultGraph";
  /** The user guide's chapter on access control (docs/guide/12-access-control.md), on the
   *  documentation site --docs-url names (#1222). */
  const guide = (anchor) => ui.docs("guide/12-access-control" + (anchor ? "#" + anchor : ""));
  const guideLink = () => el("a", { href: guide(), target: "_blank", rel: "noopener" }, "Access control, in the guide");
  /** What a dataset's Access page is for, with the guide's chapter (#1222). */
  const intro = () => el("p", { class: "page-intro muted", id: "access-intro" },
    "Who may read and write this dataset's graphs, policy by policy. ", guideLink());
  let ui = null;
  const el = (...a) => ui.el(...a);
  const page = () => document.getElementById("page-access");
  const fill = (node, ...children) => node.replaceChildren(...children.flat().filter((c) => c != null && c !== false));

  /** Who a policy is for, in words. */
  function who(p) {
    const agents = p.agents.map((a) => (a === ANYONE ? "Anyone" : a === SIGNED_IN ? "Signed-in users" : a.replace(/^.*[/#:]/, "")));
    const groups = p.groups.map((g) => "group " + g);
    return [...agents, ...groups].join(", ") || "nobody";
  }
  function badges(p) {
    const out = [];
    if (p.writeAllGraphs) out.push(el("span", { class: "access-badge write" }, "reads and writes all"));
    else if (p.readAllGraphs) out.push(el("span", { class: "access-badge read" }, "reads all"));
    if (p.readGraphs.length) out.push(el("span", { class: "access-badge read" }, `reads ${p.readGraphs.length} graph${p.readGraphs.length > 1 ? "s" : ""}`));
    if (p.writeGraphs.length) out.push(el("span", { class: "access-badge write" }, `writes ${p.writeGraphs.length} graph${p.writeGraphs.length > 1 ? "s" : ""}`));
    // Adds only, never removes (#1520).
    const appends = p.appendGraphs || [];
    if (p.appendAllGraphs) out.push(el("span", { class: "access-badge write" }, "adds to all"));
    if (appends.length) out.push(el("span", { class: "access-badge write" }, `adds to ${appends.length} graph${appends.length > 1 ? "s" : ""}`));
    return out;
  }
  /** Who administers a dataset (`admins` in the configuration): agents and groups by name. */
  const adminNames = (d) => (d.admins || []).flatMap((a, i) => [i ? ", " : null, el("span", { title: a }, a.replace(/^[a-z][a-z0-9+.-]*:\/\/.*[/#]/i, "") || a)]);
  const when = (t) => el("time", { datetime: t, title: t }, ui.fmtTime(t));
  /** Whether an answer is a proposal (auth.review, #207): the change waits for another admin. */
  const proposed = (r) => r && typeof r === "object" && r.status === "pending" && r.proposal != null;
  const PROPOSED = "Proposed: another admin approves it under Proposals on the Access page.";
  // In a frame that scrolls sideways by itself, also with the arrow keys, where the window is
  // narrower than the table (#2621).
  const table = (caption, head, rows) =>
    el("div", { class: "table-wrap", tabindex: "0", role: "region", "aria-label": caption },
      el("table", { class: "grid" }, el("caption", {}, caption),
        el("thead", {}, el("tr", {}, head.map((h) => el("th", { scope: "col" }, h)))),
        el("tbody", {}, rows)));

  // ---------- overview ----------
  async function overview() {
    const o = await ui.api("GET", "/$/access");
    const warnings = [];
    if (!o.policiesOn) warnings.push("No dataset has policies yet: every identified caller reads every dataset. Once one dataset has policies, the others are closed until they get theirs.");
    const closed = o.datasets.filter((d) => d.closed).map((d) => d.name);
    if (closed.length) warnings.push(`Closed to all but admins (no policies apply): ${closed.join(", ")}.`);
    const anonymousRowRules = o.datasets.some((d) => d.policies.some((p) => p.agents.includes(ANYONE)));
    if (anonymousRowRules && !o.anonymous) warnings.push("A policy is for Anyone, but anonymous access is off in the configuration: it applies to every identified caller only.");
    fill(page(),
      el("h2", {}, "Access"),
      el("p", { class: "page-intro muted", id: "access-intro" }, "Who may read and write each dataset. Changes are written as sparql-guard policies in ", el("code", {}, o.configFile), "'s policy files and ",
        o.review ? "apply when a second admin approves them. " : "apply at once. ", guideLink()),
      warnings.map((w) => el("p", { class: "access-warning", role: "note" }, w)),
      o.review ? await proposalsSection() : null,
      table("Datasets", ["Dataset", "Policies", "Admins", "Files", ""], o.datasets.map((d) =>
        el("tr", {},
          el("th", { scope: "row" }, el("a", { href: "/$/ui/access/" + encodeURIComponent(d.name), "data-route": true }, d.name),
            // A name pattern covers every dataset whose name starts with its prefix (#1535).
            d.pattern ? el("span", { class: "muted small" }, ` (${d.covers} dataset${d.covers === 1 ? "" : "s"})`) : null),
          el("td", {}, d.closed ? el("span", { class: "access-badge bad" }, "closed") :
            d.policies.length ? el("ul", { class: "access-list" }, d.policies.map((p) => el("li", {}, who(p), " ", badges(p)))) : el("span", { class: "muted" }, "open (no policies)")),
          el("td", {}, (d.admins || []).length ? adminNames(d) : el("span", { class: "muted" }, "–")),
          el("td", { class: "small" }, d.ownPolicies ? d.files.join(", ") : el("span", { class: "muted" }, d.entry ? `policies of ${d.entry}` : "default policies")),
          el("td", {}, el("a", { href: "/$/ui/access/" + encodeURIComponent(d.name), "data-route": true, class: "btn small" }, "Edit access"))))),
      anonymousSwitch(o),
      table("API keys", ["Label", "Agent", "Groups", "Datasets", "Expires", "Last used", "Id", ""], o.keys.map((k) =>
        el("tr", {},
          el("td", {}, k.label || el("span", { class: "muted" }, "–")),
          el("td", { class: "small" }, k.agent),
          el("td", {}, k.groups.join(", ")),
          el("td", {}, k.datasets ? k.datasets.join(", ") : "all"),
          el("td", {}, k.expires ? [k.expires, k.expired ? el("span", { class: "access-badge bad" }, " expired") : null] : "never"),
          el("td", { class: "small" }, k.lastUsed ? when(k.lastUsed) : el("span", { class: "muted" }, "not since start")),
          el("td", {}, el("code", {}, k.id)),
          el("td", {}, k.builtIn ? el("span", { class: "muted small" }, "command line") :
            el("button", { type: "button", class: "btn small", "aria-label": "Revoke key " + (k.label || k.id), onclick: () => revoke(k) }, "Revoke"))))),
      el("p", { class: "muted small" }, "Keys are kept in the configuration file as SHA-256 hashes only, so a new key is shown once."),
      newKeyForm(o),
      (o.users || []).length ? [table("Users", ["Name", "Agent", "Groups", "Datasets", "Expires"], o.users.map((u) =>
        el("tr", {},
          el("th", { scope: "row" }, u.name),
          el("td", { class: "small" }, u.agent),
          el("td", {}, u.groups.join(", ") || el("span", { class: "muted" }, "–")),
          el("td", {}, u.datasets ? u.datasets.join(", ") : "all"),
          el("td", {}, u.expires ? [u.expires, u.expired ? el("span", { class: "access-badge bad" }, " expired") : null] : "never")))),
      el("p", { class: "muted small" }, "Users sign in with a name and a password. They are added and removed in the configuration file, which keeps their passwords as hashes only.")] : null,
      table("Groups", ["Group", "Keys", "Users", "Policies"], o.groups.map((g) =>
        el("tr", {},
          el("th", { scope: "row" }, g.name, g.server ? el("span", { class: "access-badge" }, " server") : null),
          el("td", {}, String(g.keys)),
          el("td", {}, String(g.users)),
          el("td", { class: "small" }, g.policies.join(", ") || "–")))),
      o.trustedHeaders ? el("p", { class: "muted small" }, `Groups also come from the ${o.trustedHeaders.groups || "(no)"} header of the authenticating proxy.`) : null,
      await historySection());
  }

  // ---------- change history ----------
  /** A line diff of two texts: rows of [" " | "-" | "+", line]. */
  function diffLines(a, b) {
    const lines = (t) => (t === "" ? [] : t.split("\n"));
    const x = lines(a), y = lines(b);
    const n = x.length, m = y.length;
    if (n * m > 4e6) return [["-", `(${n} lines)`], ["+", `(${m} lines)`]];
    const lcs = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
    for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) lcs[i][j] = x[i] === y[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
    const out = [];
    let i = 0, j = 0;
    while (i < n || j < m) {
      if (i < n && j < m && x[i] === y[j]) { out.push([" ", x[i]]); i++; j++; }
      else if (i < n && (j === m || lcs[i + 1][j] >= lcs[i][j + 1])) out.push(["-", x[i++]]);
      else out.push(["+", y[j++]]);
    }
    return out;
  }
  /** The changed lines with two lines around them. */
  function diffView(rows) {
    const near = (k) => rows.slice(Math.max(0, k - 2), k + 3).some((r) => r[0] !== " ");
    const shown = [];
    rows.forEach((r, k) => { if (near(k)) shown.push(r); else if (shown.length && shown[shown.length - 1] !== null) shown.push(null); });
    return el("pre", { class: "access-diff" }, shown.map((r) => r === null ? el("span", { class: "muted" }, "…\n") :
      el("span", { class: r[0] === "+" ? "add" : r[0] === "-" ? "del" : "" }, r[0] + " " + r[1] + "\n")));
  }
  /** The diffs from the files `from` to the files `to` (lists of {path, text}). */
  function fileDiffs(from, to) {
    const old = new Map((from || []).map((f) => [f.path, f.text]));
    const parts = [];
    for (const f of to) {
      const was = old.get(f.path);
      old.delete(f.path);
      if (was === f.text) continue;
      parts.push(el("h4", {}, f.path, was == null ? " (new)" : ""), diffView(diffLines(was || "", f.text)));
    }
    for (const [path] of old) parts.push(el("h4", {}, path, " (no longer named)"));
    return parts;
  }
  async function showVersion(v, target) {
    const s = await ui.api("GET", "/$/access/history/" + v.version);
    const changed = fileDiffs(s.before && s.before.files, s.files);
    // API keys stay as they are on a restore: the configuration is compared without them.
    const now = fileDiffs(s.current, s.files);
    fill(target,
      el("h3", {}, `Version ${s.version}: ${s.change}`),
      changed.length ? changed : el("p", { class: "muted" }, s.before ? "No change to the files." : "The files as they were found."),
      el("h3", {}, "What a restore of it would change now"),
      now.length ? [el("p", { class: "muted small" }, "API keys are left as they are now, whatever this shows for apiKeys."), now] : el("p", { class: "muted" }, "Nothing: the files are as they were then."));
  }
  // ---------- proposals (auth.review, #207) ----------
  async function proposalsSection() {
    let list;
    try { list = await ui.api("GET", "/$/access/proposals"); } catch (e) { return null; }
    const out = el("div", { id: "access-new-key-approved" });
    const decide = async (p, how) => {
      try {
        const r = await ui.api("POST", `/$/access/proposals/${p.proposal}/${how}`);
        ui.toast(`Proposal ${p.proposal} ${how === "approve" ? "approved and made" : "rejected"}.`, "good");
        await overview();
        if (r.key) {
          fill(document.getElementById("access-new-key-approved"),
            el("p", { class: "access-warning", role: "alert" }, "The approved key, shown once: copy it now and hand it to its holder. "),
            el("p", {}, el("code", { class: "access-key" }, r.key)),
            keyNotes(r));
        }
      } catch (e) { ui.fail(e); }
    };
    const pending = list.proposals.filter((p) => p.status === "pending");
    const decided = list.proposals.filter((p) => p.status !== "pending").slice(0, 10);
    return [
      table("Proposals waiting for a second admin", ["#", "When", "By", "Change", ""], pending.length ? pending.map((p) =>
        el("tr", {},
          el("td", {}, String(p.proposal)),
          el("td", { class: "small" }, when(p.time)),
          el("td", { class: "small" }, p.by),
          el("td", {}, p.description, el("details", {}, el("summary", { class: "small" }, "Details"), el("pre", { class: "small" }, JSON.stringify(p.change, null, 2)))),
          el("td", {},
            el("button", { type: "button", class: "btn small primary", onclick: () => decide(p, "approve") }, "Approve"), " ",
            el("button", { type: "button", class: "btn small", onclick: () => decide(p, "reject") }, "Reject")))) :
        [el("tr", {}, el("td", { colspan: 5, class: "muted" }, "None."))]),
      decided.length ? el("p", { class: "muted small" }, "Lately: ", decided.map((p) => `#${p.proposal} ${p.status} by ${p.decidedBy}`).join("; ")) : null,
      out];
  }

  async function historySection() {
    let h;
    try { h = await ui.api("GET", "/$/access/history"); } catch (e) { return null; }
    if (!h.versions.length) return el("p", { class: "muted small" }, "Changes made here are kept in a history, with what changed and who changed it, and can be undone.");
    const detail = el("div", {});
    const restore = async (v) => {
      const answer = await ui.confirmDialog(`Restore version ${v.version}`, "The configuration and policy files go back to how they were then, and apply at once. API keys stay as they are now. The restore is kept as a new version, so it can be undone too.");
      if (!answer.ok) return;
      try {
        const r = await ui.api("POST", `/$/access/history/${v.version}/restore`);
        ui.toast(proposed(r) ? PROPOSED : `Version ${v.version} restored.`, "good");
        await overview();
      } catch (e) { ui.fail(e); }
    };
    return [table("History", ["Version", "When", "By", "Change", ""], h.versions.map((v, k) =>
      el("tr", {},
        el("td", {}, String(v.version)),
        el("td", { class: "small" }, when(v.time)),
        el("td", { class: "small" }, v.by || "–"),
        el("td", {}, v.change),
        el("td", {}, el("button", { type: "button", class: "btn small", onclick: () => showVersion(v, detail).catch(ui.fail) }, "Show"), " ",
          k > 0 ? el("button", { type: "button", class: "btn small", onclick: () => restore(v) }, "Restore") : null)))),
      el("p", { class: "muted small" }, `The last ${h.keep} versions are kept in .access-history next to the configuration.`),
      detail];
  }

  /** The switch for anonymous access (open data). */
  function anonymousSwitch(o) {
    const box = el("input", { type: "checkbox", checked: o.anonymous, onchange: async () => {
      box.disabled = true;
      try {
        const r = await ui.api("PUT", "/$/access/anonymous", { body: JSON.stringify({ anonymous: box.checked }), type: "application/json" });
        if (proposed(r)) ui.toast(PROPOSED, "good");
        await overview();
      } catch (e) {
        box.checked = !box.checked;
        box.disabled = false;
        alert("Not changed: " + e.message);
      }
    } });
    return el("p", { class: "access-row" }, el("label", {}, box, " Anonymous access: callers without a key or sign-in are let in, and see what policies for Anyone allow"));
  }

  async function revoke(k) {
    const own = k.own ? "This is the key you are signed in with: you will be signed out. " : "";
    if (!confirm(`${own}Revoke the key ${k.label || k.id}? Callers using it get 401 at once.`)) return;
    try {
      await ui.api("DELETE", "/$/access/keys/" + encodeURIComponent(k.id) + (k.own ? "?confirm=self" : ""));
      await overview();
    } catch (e) {
      alert("Not revoked: " + e.message);
    }
  }

  /** What a new key names that nothing knows (`warnings`, #2422): it was made all the same. */
  function keyNotes(r) {
    if (!(r.warnings || []).length) return null;
    return el("div", { class: "access-warning", id: "access-key-notes", role: "status" },
      el("p", {}, "The key was created, but check its names:"),
      el("ul", {}, r.warnings.map((w) => el("li", {}, w + "."))),
      el("p", {}, "If a name is a typing mistake, revoke the key and create another. If the policy or the dataset comes later, there is nothing to do."));
  }

  /** Offers `names` in `input`, a list with commas, for the name being typed: a browser
   *  compares its suggestions with the whole text, so each one starts with the names before. */
  function suggest(input, id, names) {
    const options = el("datalist", { id });
    input.setAttribute("list", id);
    const offer = () => {
      const [, before, space, typed] = input.value.match(/^((?:.*,)?)(\s*)(.*)/);
      const used = before.split(",").map((x) => x.trim());
      const start = before + (space || (before && !typed ? " " : ""));
      fill(options, names.filter((n) => !used.includes(n)).map((n) => el("option", { value: start + n, label: n })));
    };
    input.addEventListener("input", offer);
    offer();
    return options;
  }

  /** The form that creates an API key; the key is shown once, then only its hash is kept. */
  function newKeyForm(o) {
    const input = (label, attrs) => {
      const i = el("input", Object.assign({ type: "text" }, attrs));
      return [i, el("label", {}, label, " ", i)];
    };
    const [label, labelField] = input("Label", { placeholder: "asset team" });
    const [agent, agentField] = input("Agent IRI", { placeholder: "https://example.org/people/…", required: true, size: 36 });
    const [groups, groupsField] = input("Groups", { placeholder: "network-readers, …" });
    const [datasets, datasetsField] = input("Datasets", { placeholder: "all" });
    const [expires, expiresField] = input("Expires after", { type: "date", title: "The key works through this day (UTC)" });
    const out = el("div", { role: "status" });
    // A group that only keys have may be a mistake of before: it is not offered.
    const named = o.datasets.flatMap((d) => [...(d.admins || []), ...(d.shapeEditors || [])]).filter((a) => !/^[a-z][a-z0-9+.-]*:\/\//i.test(a));
    const knownGroups = [...new Set([...o.groups.filter((g) => g.server || g.policies.length).map((g) => g.name), ...named])].sort();
    const knownDatasets = o.datasets.filter((d) => d.attached || d.pattern).map((d) => d.name);
    const list = (v) => v.split(",").map((x) => x.trim()).filter(Boolean);
    async function create(event) {
      event.preventDefault();
      const body = { agent: agent.value.trim(), groups: list(groups.value) };
      if (label.value.trim()) body.label = label.value.trim();
      if (list(datasets.value).length) body.datasets = list(datasets.value);
      if (expires.value) body.expires = expires.value;
      try {
        const r = await ui.api("POST", "/$/access/keys", { body: JSON.stringify(body), type: "application/json" });
        await overview();
        if (proposed(r)) {
          document.getElementById("access-new-key").replaceChildren(el("p", { class: "muted", role: "status" },
            "A key for an admin is reviewed: the admin who approves it gets the key, once, to hand over."));
          return;
        }
        const shown = el("code", { class: "access-key" }, r.key);
        fill(document.getElementById("access-new-key"),
          el("p", { class: "access-warning", role: "alert" }, "Copy the key now: it is not stored and will not be shown again. "),
          el("p", {}, shown, " ", el("button", { type: "button", class: "btn small", onclick: () => ui.copyText(r.key, "Key") }, "Copy")),
          keyNotes(r));
      } catch (e) {
        fill(out, el("p", { class: "error" }, "Not created: " + e.message));
      }
    }
    // The new key goes below the form, which the page drew again (closed) after creating it.
    return [el("details", {}, el("summary", {}, "Create an API key"),
      suggest(groups, "access-groups", knownGroups), suggest(datasets, "access-datasets", knownDatasets),
      el("form", { class: "access-row", onsubmit: create }, labelField, agentField, groupsField, datasetsField, expiresField,
        el("button", { type: "submit", class: "btn primary" }, "Create")),
      out),
      el("div", { id: "access-new-key" })];
  }

  /** "View as": open the query page of `name` as another caller, to check what they see. */
  function viewAsForm(name, policies) {
    const agent = el("input", { type: "text", size: 36, placeholder: "agent IRI; empty for anonymous", "aria-label": "Agent IRI to view as" });
    const groups = el("input", { type: "text", placeholder: "groups, comma separated", "aria-label": "Groups to view as", list: "view-as-groups" });
    const known = [...new Set(policies.flatMap((p) => p.groups))];
    const open = (event) => {
      event.preventDefault();
      const g = groups.value.split(",").map((x) => x.trim()).filter(Boolean);
      if (!agent.value.trim() && g.length) { ui.toast("An anonymous caller has no groups: give an agent IRI.", "bad"); return; }
      ui.viewAs.set({ agent: agent.value.trim() || null, groups: g });
      ui.go("query/" + encodeURIComponent(name));
    };
    return el("details", {}, el("summary", {}, "View as someone else"),
      el("p", { class: "muted small" }, "Opens the query page with that caller's access to every dataset, until you stop it in the banner. Saved changes apply at once."),
      el("datalist", { id: "view-as-groups" }, known.map((g) => el("option", { value: g }))),
      el("form", { class: "access-row", onsubmit: open }, agent, groups, el("button", { type: "submit", class: "btn" }, "Open the query page as them")));
  }

  // ---------- the graph access matrix of one dataset ----------
  /** The levels a policy has on a graph: appending (#1520) adds, never removes, and reads
   *  nothing by itself, so it goes with reading or not. */
  const LEVELS = [["", "none"], ["read", "read"], ["append", "add only"], ["read+append", "read, add only"], ["write", "write"]];
  /** The level of policy `p` on graph `g`: one of LEVELS' values. */
  function level(p, g) {
    const appends = p.appendGraphs || [];
    const of = (read, append) => (read && append ? "read+append" : append ? "append" : read ? "read" : "");
    if (g === "*") return p.writeAllGraphs ? "write" : of(p.readAllGraphs, p.appendAllGraphs);
    if (p.writeGraphs.includes(g)) return "write";
    return of(p.readGraphs.includes(g), appends.includes(g));
  }
  function setLevel(p, g, v) {
    const read = v === "read" || v === "read+append" || v === "write";
    const append = v === "append" || v === "read+append";
    if (g === "*") { p.writeAllGraphs = v === "write"; p.readAllGraphs = read; p.appendAllGraphs = append; return; }
    p.readGraphs = p.readGraphs.filter((x) => x !== g);
    p.writeGraphs = p.writeGraphs.filter((x) => x !== g);
    p.appendGraphs = (p.appendGraphs || []).filter((x) => x !== g);
    if (read && v !== "write") p.readGraphs.push(g);
    if (append) p.appendGraphs.push(g);
    if (v === "write") p.writeGraphs.push(g);
  }
  const slug = (s) => s.replace(/^.*[/#:]/, "").replace(/[^A-Za-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "policy";

  async function matrix(name) {
    // A name pattern (#1535) is no dataset of its own, so it has no graphs to list.
    const [o, g] = await Promise.all([ui.api("GET", "/$/access"),
      name.endsWith("*") ? { graphs: [] } : ui.api("GET", `/$/access/datasets/${encodeURIComponent(name)}/graphs`)]);
    const d = o.datasets.find((x) => x.name === name);
    if (!d) { fill(page(), el("p", { class: "error" }, `No dataset ${name}.`)); return; }
    // Working copies; saved policy by policy.
    const policies = d.policies.filter((p) => p.id).map((p) => JSON.parse(JSON.stringify(p)));
    // Row rules are saved by their own section, which changes the working copies in place.
    const key = (p) => JSON.stringify({ ...p, rowRules: undefined, hideReferences: undefined });
    const saved = new Map(policies.map((p) => [p.id, key(p)]));
    const graphs = [{ graph: "*", label: "All graphs" }, { graph: DEFAULT_GRAPH, label: "Default graph" }, ...g.graphs];
    const status = el("p", { class: "muted small", role: "status" });
    const isEmpty = (p) => !p.readAllGraphs && !p.writeAllGraphs && !p.appendAllGraphs && !p.readGraphs.length && !p.writeGraphs.length && !(p.appendGraphs || []).length;
    // A column never saved counts once it grants something; an empty one has nothing to save.
    const unsaved = () => policies.filter((p) => (saved.has(p.id) ? saved.get(p.id) !== key(p) : !isEmpty(p)));
    const render = () => {
      const changed = unsaved();
      status.textContent = changed.length ? `${changed.length} unsaved change${changed.length > 1 ? "s" : ""}` : "Saved";
      fill(grid, el("caption", {}, `Graph access of ${name}`),
        el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Graph"), el("th", { scope: "col" }, "Triples"),
          policies.map((p) => el("th", { scope: "col", title: p.id }, who(p))))),
        el("tbody", {}, graphs.map((row) => el("tr", {},
          el("th", { scope: "row" }, row.label ? [row.label, el("br"), el("span", { class: "muted small" }, row.graph === "*" ? "" : row.graph)] : row.graph),
          el("td", { class: "access-num" }, row.triples != null ? ui.fmtNum(row.triples) : ""),
          policies.map((p) => el("td", {}, el("select", {
            "aria-label": `${who(p)} on ${row.label || row.graph}`,
            onchange: (e) => { setLevel(p, row.graph, e.target.value); render(); },
          }, LEVELS.map(([v, label]) => {
            const o = el("option", { value: v }, label);
            o.selected = level(p, row.graph) === v;
            return o;
          }))))))));
    };
    const grid = el("table", { class: "grid matrix" });
    // The row rules section, once it is there: a new column can start from one of its templates.
    let rules = null;
    const template = el("select", { "aria-label": "Row rule to start with" },
      [["", "no row rule"], ...(window.TripleTrailRowRules ? window.TripleTrailRowRules.TEMPLATES : []).map((t) => [t.id, t.label])].map(([v, label]) => el("option", { value: v }, label)));
    const principal = el("input", { type: "text", placeholder: "group name, agent IRI, anyone or signed-in", "aria-label": "Who the new column is for" });
    const addColumn = () => {
      const v = principal.value.trim();
      if (!v) return;
      const p = { id: "", agents: [], groups: [], readAllGraphs: false, writeAllGraphs: false, appendAllGraphs: false, readGraphs: [], writeGraphs: [], appendGraphs: [] };
      if (v.toLowerCase() === "anyone") p.agents.push(ANYONE);
      else if (v.toLowerCase() === "signed-in") p.agents.push(SIGNED_IN);
      else if (/^[a-z][a-z0-9+.-]*:/i.test(v) && !/\s/.test(v) && v.includes(":") && !v.startsWith("tripletrail:")) p.agents.push(v);
      else p.groups.push(v);
      p.id = `urn:tripletrail:access:${encodeURIComponent(name)}:${slug(v)}`;
      if (policies.some((x) => x.id === p.id)) { ui.toast("There is a column for that already."); return; }
      policies.push(p);
      principal.value = "";
      render();
      if (rules) rules.added(p, template.value);
      template.value = "";
    };
    const prefix = el("input", { type: "text", placeholder: "urn:network:release:", "aria-label": "Graph prefix" });
    const column = el("select", { "aria-label": "Column" });
    const bulkLevel = el("select", { "aria-label": "Level" }, [...LEVELS.slice(1), LEVELS[0]].map(([v, label]) => el("option", { value: v }, label)));
    const refreshColumns = () => fill(column, policies.map((p, i) => el("option", { value: i }, who(p))));
    const bulk = () => {
      const p = policies[column.value];
      if (!p || !prefix.value) return;
      const hits = g.graphs.filter((x) => x.graph.startsWith(prefix.value));
      for (const x of hits) setLevel(p, x.graph, bulkLevel.value);
      ui.toast(`${hits.length} graph${hits.length === 1 ? "" : "s"} set.`);
      render();
    };
    const save = async () => {
      const changed = unsaved();
      try {
        let proposals = 0;
        for (const p of changed) {
          const empty = isEmpty(p);
          let r = null;
          if (empty && saved.has(p.id)) r = await ui.api("DELETE", `/$/access/datasets/${encodeURIComponent(name)}/policies`, { params: { id: p.id } });
          else if (!empty) r = await ui.api("PUT", `/$/access/datasets/${encodeURIComponent(name)}/policies`, { body: JSON.stringify(p), type: "application/json" });
          if (proposed(r)) proposals++;
          else if (empty) saved.delete(p.id); else saved.set(p.id, key(p));
        }
        ui.toast(proposals ? `${proposals === 1 ? "The change is" : proposals + " changes are"} proposed: another admin approves ${proposals === 1 ? "it" : "them"} on the Access page.` : "Access saved.", "good");
      } catch (e) { ui.fail(e); }
      render();
    };
    const blank = d.policies.filter((p) => !p.id).length;
    rules = await rowRulesIfAny(name, d, policies, (p) => { saved.set(p.id, key(p)); render(); });
    fill(page(),
      el("p", {}, el("a", { href: "/$/ui/access", "data-route": true }, "← Access")),
      el("h2", {}, `Access to ${name}`),
      intro(),
      !d.editable ? el("p", { class: "access-warning" }, "These policies are not in Turtle (.ttl) files and cannot be edited here.") : null,
      d.pattern ? el("p", { class: "muted" }, `These policies apply to every dataset whose name starts with ${name.slice(0, -1)} and that has no entry of its own.`) : null,
      !d.ownPolicies ? el("p", { class: "muted" }, `This dataset uses ${d.entry ? `the policies of ${d.entry}` : "the default policies"}. Saving gives it its own policy file, starting as a copy of them.`) : null,
      (d.admins || []).length ? el("p", { id: "access-admins" }, "Admins: ", adminNames(d), ". They may create, swap, back up and delete ", d.pattern ? "these datasets" : "this dataset",
        ", and read and write all of it. Set in ", el("code", {}, "admins"), " in the configuration file.") : null,
      blank ? el("p", { class: "muted small" }, `${blank} polic${blank > 1 ? "ies" : "y"} without an IRI are not shown and stay as they are.`) : null,
      el("div", { class: "access-scroll" }, grid),
      el("div", { class: "access-row" }, principal, rules && rules.added ? el("label", {}, "with ", template) : null,
        el("button", { type: "button", class: "btn", onclick: addColumn }, "Add column")),
      el("details", {}, el("summary", {}, "Grant many graphs at once"),
        el("div", { class: "access-row" }, el("label", {}, "Graphs starting with ", prefix), el("label", {}, " to ", column), el("label", {}, " as ", bulkLevel),
          el("button", { type: "button", class: "btn", onclick: bulk, onfocus: refreshColumns }, "Apply"))),
      el("div", { class: "access-row" }, el("button", { type: "button", class: "btn primary", onclick: save, disabled: !d.editable }, "Save"), status),
      rules && rules.box,
      viewAsForm(name, policies));
    refreshColumns();
    render();
  }

  // ---------- row rules of one dataset (enterprise#8) ----------
  /** The row rules section in the enterprise build (the licence answer says whether its
   *  rules are enforced); nothing in the open build, which refuses them. `{box, added}`: the
   *  section, and what to call with a new policy and the template it starts from.
   *  `stored(policy)` is called when a policy was saved with its rules. */
  async function rowRulesIfAny(name, d, policies, stored) {
    let licence = null;
    try { licence = (await ui.api("GET", "/$/license")).rowPolicies; } catch { licence = null; }
    if (!licence || !licence.enforced || !window.TripleTrailRowRules) return null;
    return rowRules(name, d, policies, licence, stored);
  }
  const RULES = () => window.TripleTrailRowRules;
  // The height of a line in the Turtle view, as `.access-editor` has it.
  const LINE = 18;
  const short = (iri) => { const n = String(iri || "").replace(/^<|>$/g, "").replace(/^.*[/#:]/, ""); try { return decodeURIComponent(n) || iri; } catch (e) { return n || iri; } };
  const ruleLabel = (rule) => (RULES().KINDS.find((k) => "sg:" + k.kind === rule) || { label: rule }).label;
  /** The mark of a term only TripleTrail enforces (enterprise#120): a short label, and the
   *  reason a keyboard or a click opens. Text, not only colour. */
  const nativeMark = (t) => el("details", { class: "access-native" },
    el("summary", { title: t.reason }, "TripleTrail only: ", el("code", {}, t.label)),
    el("p", { class: "small" }, t.reason));
  const nativeMarks = (terms) => (terms && terms.length ? el("div", { class: "access-native-list" }, terms.map(nativeMark)) : null);

  /**
   * The row rules of a dataset's policies, and a builder for new ones: the class, the
   * conditions, the shape's Turtle, a preview for a caller, then saved as a shape and a rule.
   * `policies`: the page's working copies, with `rowRules` as the server gave them.
   */
  async function rowRules(name, d, policies, licence, stored) {
    const box = el("section", { class: "access-rows", "aria-labelledby": "access-rows-h" });
    const ds = encodeURIComponent(name);
    let offered;
    try { offered = await ui.api("GET", `/$/access/datasets/${ds}/shapes`); } catch (e) {
      return { box: el("section", {}, el("h3", {}, "Row rules"), el("p", { class: "muted" }, "Row rules cannot be shown: " + e.message)) };
    }
    const editable = d.editable && licence.editable;
    const shapeOf = (id) => offered.shapes.find((s) => s.id === id);
    const saveRules = async (p, rules) => {
      const body = { ...p, rowRules: rules };
      const r = await ui.api("PUT", `/$/access/datasets/${ds}/policies`, { body: JSON.stringify(body), type: "application/json" });
      if (proposed(r)) { ui.toast(PROPOSED); return false; }
      p.rowRules = rules;
      stored(p);
      return true;
    };
    const list = () => {
      const rows = [];
      for (const p of policies.filter((p) => p.id)) {
        for (const r of p.rowRules || []) {
          const shape = shapeOf(r.shape);
          rows.push(el("tr", {},
            el("th", { scope: "row" }, who(p)),
            el("td", {}, ruleLabel(r.rule), nativeMarks([RULES().nativeRule(r.rule.replace(/^sg:/, ""), offered.nativeTerms)].filter(Boolean))),
            el("td", {}, shape ? el("details", {}, el("summary", { title: r.shape }, short(r.shape)), el("pre", { class: "access-turtle" }, shape.turtle)) : el("span", { title: r.shape }, short(r.shape)),
              shape && shape.copyOf ? copyNote(shape, r.rule.replace(/^sg:/, ""), p.id) : null),
            el("td", {}, editable && shape ? el("button", { type: "button", class: "btn small", title: shape.form ? "Open this rule's shape in the builder" : "Open this rule's shape as Turtle: the builder has no form for all of it",
              onclick: () => (shape.form ? openInBuilder : openAsTurtle)(shape, r.rule.replace(/^sg:/, ""), p.id) }, "Edit") : null,
            editable ? el("button", { type: "button", class: "btn small", onclick: async () => {
              try {
                if (!(await saveRules(p, RULES().withoutRule(p.rowRules, r)))) return;
                // By another rule, or by a shape that asks to meet it too.
                const used = policies.some((x) => (x.rowRules || []).some((y) => y.shape === r.shape))
                  || offered.shapes.some((x) => x.id !== r.shape && x.turtle.includes(`<${r.shape}>`));
                if (!used && shape) await ui.api("DELETE", `/$/access/datasets/${ds}/shapes`, { params: { id: r.shape } });
                ui.toast("Rule removed.", "good");
                offered = await ui.api("GET", `/$/access/datasets/${ds}/shapes`);
                draw();
              } catch (e) { ui.fail(e); }
            } }, "Remove") : null)));
        }
      }
      return rows.length
        ? table("Row rules in force", ["Policy", "Rule", "Shape", ""], rows)
        : el("p", { class: "muted" }, "No policy of this dataset has row rules: whoever reads a graph sees all of it.");
    };

    // ---- copies of the dataset's own shapes (enterprise#330) ----
    // A rule never uses the dataset's shape itself: whoever changes that one to validate the
    // data would change who sees it. The page says what became of the source of a copy.
    const nameOf = (iri) => { const s = (offered.datasetShapes || []).find((x) => x.shape === iri); return (s && s.label) || short(iri); };
    const copyNote = (shape, kind, policy) => {
      const c = shape.copyOf, source = el("span", { title: c.shape }, nameOf(c.shape));
      const why = (c.refused || {})[kind];
      if (c.state === "same") return el("p", { class: "muted small" }, "A copy of the dataset's shape ", source, ", the same as it is now.");
      if (c.state === "gone") return el("p", { class: "access-about small" }, "A copy of ", source, ", which the dataset's shapes no longer have. The rule goes on with the copy.");
      if (c.state !== "changed") return el("p", { class: "access-about small" }, "A copy of ", source, ". The dataset's shapes cannot be read now: " + (c.error || "unknown") + ".");
      return el("div", { class: "access-about small" }, el("p", {}, "A copy of ", source, ". The dataset's shape and the copy now differ; the rule uses the copy."),
        c.turtle && c.was != null ? el("details", {}, el("summary", {}, "Show the difference"), diffView(diffLines(c.was, c.turtle))) : null,
        why ? el("p", {}, "The dataset's version cannot be used for this rule: " + why + ".")
          : editable && c.turtle ? el("button", { type: "button", class: "btn small", onclick: () => takeOver(shape, kind, policy) }, "Take the dataset's version over") : null);
    };
    /** Opens the builder with the dataset's version of a copy, to preview and save. */
    const takeOver = (shape, kind, policy) => {
      Object.assign(state, { kind, policy, from: null, existing: "", id: shape.id, editing: shape.id, edited: false, textOnly: false, open: true, picking: false, template: "", filled: "",
        turtle: shape.copyOf.turtle, error: "", copy: { shape: shape.copyOf.shape, withoutValue: shape.copyOf.withoutValue || [] } });
      callerFromPolicy();
      draw();
      builder.scrollIntoView({ block: "nearest" });
      refocus("Preview as agent");
    };
    /** Fills the builder with a copy of the dataset's shape `s`. */
    const useCopy = async (s) => {
      const same = offered.shapes.find((x) => x.copyOf && x.copyOf.shape === s.shape && x.copyOf.state === "same");
      if (same) { pick({ existing: same.id }); return; }
      const id = RULES().shapeId(name, "copy", s.shape, offered.shapes.map((x) => x.id));
      try {
        const c = await ui.api("GET", `/$/access/datasets/${ds}/shapes`, { params: { copy: s.shape, id } });
        pick({ id, turtle: c.turtle, copy: { shape: s.shape, withoutValue: c.withoutValue || [] } });
      } catch (e) { ui.fail(e); }
    };
    /** The builder with another shape: an existing one, a copy, or with nothing given a new one. */
    const pick = (chosen) => {
      Object.assign(state, { existing: "", id: "", editing: "", from: null, edited: false, textOnly: false, copy: null, picking: false, error: "" }, chosen);
      drawBuilder();
      const at = builder.querySelector(".access-pick summary");
      if (at) at.focus();
    };
    /** "Use an existing shape": the policy file's shapes and the dataset's, by name. */
    const picker = () => {
      const about = (classes) => el("span", { class: "muted small" }, classes && classes.length ? " about " + classes.map(short).join(", ") : " names no class");
      const fits = (text) => !state.sought || text.join(" ").toLowerCase().includes(state.sought.toLowerCase());
      const lists = el("div", { class: "access-shapes", role: "region", "aria-label": "Shapes to use", tabindex: "0" });
      const group = (title, all, shown, none) => el("section", {}, el("h4", {}, title),
        shown.length ? el("ul", {}, shown) : el("p", { class: "muted small" }, all.length ? "No shape here has that in its name." : none));
      const drawLists = () => {
        const own = offered.shapes, theirs = offered.datasetShapes || [];
        fill(lists,
          group("In the policy file", own, own.filter((x) => fits([x.label || "", x.id, ...(x.classes || [])])).map((x) => el("li", {},
            el("button", { type: "button", class: "btn small", title: x.id, "aria-pressed": String(state.existing === x.id), onclick: () => pick({ existing: x.id }) }, x.label || short(x.id)), about(x.classes))),
            "The policy file has no shapes yet."),
          group("The dataset's shapes", theirs, theirs.filter((x) => fits([x.label || "", x.shape, ...x.classes])).map((x) => {
            const why = x.refused[state.kind], label = x.label || short(x.shape);
            return el("li", {}, why ? el("span", { title: x.shape }, label)
              : el("button", { type: "button", class: "btn small", title: x.shape, "aria-pressed": String(!!state.copy && state.copy.shape === x.shape), onclick: () => useCopy(x) }, label), about(x.classes),
              why ? el("p", { class: "muted small" }, "Not for this rule: " + why + ".") : null);
          }), offered.datasetShapesError ? "They cannot be read now: " + offered.datasetShapesError
            : "The dataset has no shapes of its own. Those written on the Shapes page, or loaded with the data, are listed here."));
      };
      drawLists();
      return el("details", { class: "access-pick", open: state.picking, ontoggle: (e) => { state.picking = e.target.open; } }, el("summary", {}, "Use an existing shape"),
        el("p", { class: "muted small" }, "A shape of the dataset is copied into the policy file. Later changes to it do not change the rule; this page then shows the difference."),
        el("input", { type: "search", "aria-label": "Search the shapes by name", placeholder: "name or class", value: state.sought, oninput: (e) => { state.sought = e.target.value.trim(); drawLists(); } }),
        lists);
    };
    /** The copy that is about to be saved: what it is, and what validation lets pass. */
    const copyView = () => {
      const c = state.copy, why = ((offered.datasetShapes || []).find((x) => x.shape === c.shape) || { refused: {} }).refused[state.kind];
      return [
        why ? el("p", { class: "error small", role: "alert" }, "This shape cannot be used for this rule: " + why + ".") : null,
        el("p", { class: "access-about", role: "note" }, "A copy of the dataset's shape ", el("span", { title: c.shape }, nameOf(c.shape)), ", as it will be kept in the policy file. Later changes to the dataset's shape do not change the rule."),
        !/sh:target/.test(state.turtle) ? el("p", { class: "access-about small", role: "note" }, "The shape names no class, so the rule is about every resource.") : null,
        state.kind !== "hideProperties" && c.withoutValue.length ? el("p", { class: "access-about small", role: "note" },
          `A resource with no ${c.withoutValue.map(short).join(", no ")} at all also meets this shape: validation lets a missing value pass. To leave those out, the shape needs sh:minCount 1 there.`) : null,
        el("pre", { class: "access-turtle" }, state.turtle)];
    };

    // ---- the builder ----
    // `anyOf`: the "any of" groups (sh:or, enterprise#119). `editing`: the IRI of the saved
    // shape opened in the builder, which saving rewrites; "" for a new shape.
    const state = { policy: (policies.find((p) => p.id) || {}).id || "", kind: "visibleIf", target: "", targetNodes: [], conditions: [], anyOf: [], noneOf: [], nodes: [], properties: [], existing: "", editing: "", turtle: "", edited: false, textOnly: false, open: false, template: "", filled: "", copy: null, picking: false, sought: "" };
    let props = [];
    // What a step backwards reaches is a resource.
    const kindOf = (path) => String(path[path.length - 1]).startsWith("^") ? "iri" : RULES().valueKind(props.find((p) => p.path === path[path.length - 1]));
    const loadProps = async () => {
      props = [];
      if (!state.target) return;
      try {
        const r = await ui.api("GET", `/$/access/datasets/${ds}/shapes`, { params: { class: state.target } });
        props = r.properties || [];
      } catch { props = []; }
    };
    const regenerate = () => {
      if (state.edited || state.existing || state.copy) return;
      try {
        const taken = offered.shapes.map((s) => s.id);
        state.id = state.id || RULES().shapeId(name, state.kind, state.target, taken);
        state.turtle = RULES().turtle({ ...state }, kindOf);
        state.error = "";
      } catch (e) { state.turtle = ""; state.error = e.message; }
    };
    /** Opens a saved shape in the builder (enterprise#119), from the form the server read from
     *  it; `kind` and `policy` are those of the rule it came from, when it came from one. */
    const openInBuilder = async (shape, kind, policy) => {
      const f = shape.form;
      // The rule it was opened from, which saving replaces (its kind may change here).
      state.from = policy && kind ? { policy, rule: "sg:" + kind, shape: shape.id } : null;
      const copy = (c) => ({ ...c, path: [...c.path] });
      if (f.properties.length) kind = "hideProperties";
      else if (!kind || kind === "hideProperties") {
        const used = (shape.usedBy || []).map((u) => u.rule.replace(/^sg:/, "")).find((k) => k !== "hideProperties");
        kind = used || (state.kind === "hideProperties" ? "visibleIf" : state.kind);
      }
      Object.assign(state, { kind, target: f.target, conditions: f.conditions.map(copy), anyOf: f.anyOf.map((g) => g.map(copy)), properties: [...f.properties],
        targetNodes: [...(f.targetNodes || [])], noneOf: (f.noneOf || []).map(copy), nodes: [...(f.nodes || [])], byNodes: !!f.targetNodes,
        existing: "", id: shape.id, editing: shape.id, edited: false, textOnly: false, open: true, template: "", filled: "", copy: null });
      if (policy) { state.policy = policy; callerFromPolicy(); }
      await loadProps();
      draw();
      builder.scrollIntoView({ block: "nearest" });
    };
    /** Opens a saved shape that the builder has no form for, as Turtle: it is saved as typed. */
    const openAsTurtle = (shape, kind, policy) => {
      Object.assign(state, { kind, policy, from: { policy, rule: "sg:" + kind, shape: shape.id }, existing: "", id: shape.id, editing: shape.id,
        turtle: shape.turtle, edited: true, textOnly: true, error: "", open: true, template: "", filled: "", copy: null });
      callerFromPolicy();
      draw();
      builder.scrollIntoView({ block: "nearest" });
      refocus("The shape's Turtle");
    };
    const builder = el("div", { class: "access-builder" });
    const result = el("div", { class: "access-preview", "aria-live": "polite" });
    const datalist = el("datalist", { id: "access-row-props" });
    const policyOf = () => policies.find((p) => p.id === state.policy);
    const agentInput = el("input", { type: "text", placeholder: "agent IRI, or anonymous", "aria-label": "Preview as agent" });
    const groupsInput = el("input", { type: "text", placeholder: "groups, separated by commas", "aria-label": "Preview with groups" });
    const callerFromPolicy = () => {
      const p = policyOf();
      if (!p) return;
      const agent = p.agents.find((a) => a !== ANYONE && a !== SIGNED_IN);
      agentInput.value = agent || (p.agents.includes(SIGNED_IN) ? "https://example.org/someone" : "");
      groupsInput.value = p.groups.join(", ");
    };
    const change = () => {
      const p = policyOf();
      const id = state.existing || state.id;
      const from = state.from && p && state.from.policy === p.id && !state.existing ? state.from : null;
      const rules = from ? RULES().withoutRule(p.rowRules, from) : p && p.rowRules;
      return { shapes: state.existing ? [] : [{ id, turtle: state.turtle }], policy: p ? { ...p, rowRules: RULES().withRule(rules, { rule: "sg:" + state.kind, shape: id }) } : null };
    };
    const preview = async () => {
      fill(result, el("p", { class: "muted" }, "Counting…"));
      try {
        const groups = groupsInput.value.split(",").map((g) => g.trim()).filter(Boolean);
        const r = await ui.api("POST", `/$/access/datasets/${ds}/preview`, { body: JSON.stringify({ ...change(), agent: agentInput.value.trim() || "anonymous", groups }), type: "application/json" });
        const changed = r.classes.filter((c) => c.visibleNow !== c.visibleAfter);
        const example = (iris) => iris && iris.length ? iris.map((i) => el("a", { href: "/$/ui/describe?iri=" + encodeURIComponent(i) + "&dataset=" + ds, title: i, "data-route": true }, short(i))).flatMap((a, i) => (i ? [", ", a] : [a])) : "—";
        fill(result,
          el("p", {}, !r.read ? "This caller reads nothing of the dataset." : changed.length ? `${changed.length} class${changed.length > 1 ? "es" : ""} would change for this caller.` : "Nothing this caller sees would change."),
          r.read ? table(`What ${r.agent || "an anonymous caller"} would see`, ["Class", "Instances", "Visible now", "Visible after", "Hidden after, for example", "Visible after, for example", "Editable of those judged"],
            r.classes.map((c) => el("tr", { class: c.visibleNow !== c.visibleAfter ? "changed" : "" },
              el("th", { scope: "row", title: c.class }, short(c.class)),
              el("td", { class: "access-num" }, ui.fmtNum(c.instances)),
              el("td", { class: "access-num" }, ui.fmtNum(c.visibleNow)),
              el("td", { class: "access-num" }, ui.fmtNum(c.visibleAfter)),
              el("td", {}, example(c.hidden)),
              el("td", {}, example(c.visible)),
              el("td", { class: "access-num" }, c.sampled != null ? `${c.sampledEditable} of ${c.sampled}` : "")))) : null);
      } catch (e) { fill(result, el("p", { class: "error" }, e.message)); }
    };
    const save = async () => {
      const p = policyOf();
      if (!p) { ui.toast("Choose a policy first."); return; }
      try {
        const c = change();
        for (const shape of c.shapes) {
          const r = await ui.api("PUT", `/$/access/datasets/${ds}/shapes`, { body: JSON.stringify(shape), type: "application/json" });
          if (proposed(r)) { ui.toast(PROPOSED + " Save the rule once the shape is approved."); return; }
        }
        if (await saveRules(p, c.policy.rowRules)) ui.toast("Row rule saved.", "good");
        offered = await ui.api("GET", `/$/access/datasets/${ds}/shapes`);
        Object.assign(state, { targetNodes: [], byNodes: false, conditions: [], anyOf: [], noneOf: [], nodes: [], properties: [], existing: "", id: "", editing: "", from: null, edited: false, textOnly: false, filled: "", copy: null });
        draw();
      } catch (e) { ui.fail(e); }
    };
    const select = (label, value, options, onchange) => {
      const s = el("select", { "aria-label": label, onchange: (e) => onchange(e.target.value) }, options.map(([v, text]) => {
        const o = el("option", { value: v }, text);
        o.selected = v === value;
        return o;
      }));
      return s;
    };
    /** Values of the data to tick, with their uses, in the set `chosen`. */
    const ticks = (legend, items, chosen) => (items.length ? el("fieldset", { class: "access-group access-ticks" }, el("legend", {}, legend),
      items.map((x) => {
        const box = el("input", { type: "checkbox", onchange: (e) => { if (e.target.checked) chosen.add(x.value); else chosen.delete(x.value); } });
        box.checked = chosen.has(x.value);
        return el("label", { title: x.value }, box, " ", RULES().isIri(x.value) ? short(x.value) : x.value, el("span", { class: "muted small" }, ` (${ui.fmtNum(x.uses)})`));
      })) : null);
    // What was typed and ticked for the template on the page (enterprise#329).
    let given = {};
    const startTemplate = (id) => {
      given = { path: "", chosen: new Set(), other: "", date: new Date().toISOString().slice(0, 10) };
      Object.assign(state, { targetNodes: [], byNodes: false, noneOf: [], nodes: [], template: id, filled: "", existing: "", id: "", editing: "", from: null, edited: false, textOnly: false, copy: null });
      offerFor(id);
    };
    /** Fills in what the data suggests for template `id`: its likely property. */
    const offerFor = (id) => {
      given.path = ""; given.chosen = new Set(); given.values = [];
      if (!id) return;
      const fits = RULES().suggested(id, props);
      if (RULES().TEMPLATES.find((t) => t.id === id).asks === "properties") given.chosen = new Set(fits.filter((p) => p.likely).map((p) => p.path));
      else if (fits.length && fits[0].likely) given.path = fits[0].path;
    };
    const steps = (text) => text.split(/\s+/).filter((x) => x && x !== "/");
    const lines = (text) => text.split("\n").map((x) => x.trim()).filter(Boolean);
    /** The questions of the chosen template, and the button that fills in the builder. */
    const drawTemplate = (focus) => {
      const t = RULES().TEMPLATES.find((x) => x.id === state.template);
      const fits = RULES().suggested(t.id, props);
      const values = el("div", {});
      const problem = el("p", { class: "error small", role: "alert" });
      const loadValues = async () => {
        const path = steps(given.path);
        given.values = [];
        given.chosen = new Set();
        fill(values);
        if (t.asks !== "values" || !state.target || path.length !== 1 || !RULES().isIri(path[0])) return;
        const asked = given;
        try {
          const r = await ui.api("GET", `/$/access/datasets/${ds}/shapes`, { params: { class: state.target, property: path[0] } });
          if (asked !== given || steps(given.path)[0] !== path[0]) return;
          given.values = r.values || [];
        } catch { given.values = []; }
        fill(values, ticks("Values in the data", given.values, given.chosen));
      };
      const other = (label, hint) => el("label", { class: "access-other" }, label,
        el("textarea", { rows: 2, "aria-label": label, placeholder: hint, onchange: (e) => { given.other = e.target.value; } }, given.other));
      const use = () => {
        try {
          const all = [...given.chosen, ...lines(given.other)];
          const rule = RULES().fromTemplate(t.id, { target: state.target, path: steps(given.path), values: all, properties: all, date: given.date });
          // A name that is no IRI, or a value that is no date, is said here.
          RULES().turtle({ ...rule, id: "urn:x" }, kindOf);
          Object.assign(state, rule, { template: "", id: "", filled: t.label });
        } catch (e) { problem.textContent = e.message + "."; return; }
        drawBuilder("Rule");
      };
      fill(datalist, fits.map((p) => el("option", { value: p.path }, `${short(p.path)} (${p.uses})`)));
      const none = state.target && !fits.length;
      fill(builder,
        starts(),
        el("p", { class: "access-about" }, t.about),
        el("div", { class: "access-row" },
          el("label", {}, t.asks === "properties" ? "On resources of " : "Resources of ", select("Class", state.target, [["", t.asks === "properties" ? "every class" : "choose a class"], ...classOptions()],
            async (v) => { state.target = v; await loadProps(); if (state.template !== t.id) return; offerFor(t.id); drawTemplate("Class"); }))),
        none ? el("p", { class: "muted small", role: "note" }, "No property of this class in the data fits. You can still type the IRI of one.") : null,
        t.asks === "properties"
          ? [ticks("Properties to hide", fits.map((p) => ({ value: p.path, uses: p.uses })), given.chosen), other("Other properties, one a line", "http://example.org/phone")]
          : el("div", { class: "access-row" }, el("label", {}, t.property + " ", el("input", { type: "text", list: "access-row-props", value: given.path, "aria-label": t.property, placeholder: "property IRI",
            onchange: (e) => { given.path = e.target.value; loadValues(); } }))),
        t.asks === "values" ? [values, other("Other values, one a line", "")] : null,
        t.asks === "date" ? el("div", { class: "access-row" }, el("label", {}, "Released up to and including ", el("input", { type: "date", value: given.date, "aria-label": "Released up to and including",
          onchange: (e) => { given.date = e.target.value; } }))) : null,
        problem,
        el("div", { class: "access-row" }, el("button", { type: "button", class: "btn primary", onclick: use }, "Fill in the rule"),
          el("button", { type: "button", class: "btn", onclick: () => { state.template = ""; drawBuilder("Start from"); } }, "Cancel")));
      loadValues();
      refocus(focus);
    };
    const refocus = (label) => { if (label) { const x = [...builder.querySelectorAll("[aria-label]")].find((n) => n.getAttribute("aria-label") === label); if (x) x.focus(); } };
    const choosePolicy = () => el("label", {}, "Policy ", select("Policy", state.policy, policies.filter((p) => p.id).map((p) => [p.id, who(p)]), (v) => { state.policy = v; callerFromPolicy(); }));
    const starts = () => el("div", { class: "access-row" }, choosePolicy(),
      el("label", {}, " Start from ", select("Start from", state.template, [["", "an empty rule"], ...RULES().TEMPLATES.map((t) => [t.id, t.label])],
        (v) => { startTemplate(v); drawBuilder("Start from"); })));
    const classOptions = () => {
      const classes = offered.classes.map((c) => [c.class, `${short(c.class)} (${ui.fmtNum(c.instances)})`]);
      // A saved shape's class may have no instances yet.
      if (state.target && !classes.some(([c]) => c === state.target)) classes.push([state.target, short(state.target)]);
      return classes;
    };
    // The choice of the resources by name, in place of a class.
    const NODES = "urn:tripletrail:access:nodes";
    /**
     * The shape's Turtle to edit, and what saving it would refuse (enterprise#332): each on
     * its line, in words after the line's end, and in the list below for a screen reader and
     * for lines out of view. The server checks it a moment after the last key; only the marks
     * are drawn again, so that typing in a long shape stays smooth.
     */
    const turtleView = () => {
      const marks = el("div", { class: "access-marks", "aria-hidden": "true" });
      const said = el("div", { id: "access-turtle-problems", class: "access-problems", role: "status" });
      const area = el("textarea", { class: "access-turtle", rows: Math.min(24, Math.max(8, state.turtle.split("\n").length + 1)), wrap: "off", spellcheck: "false", "aria-label": "The shape's Turtle", "aria-describedby": "access-turtle-problems" }, state.turtle);
      const follow = () => { marks.style.transform = `translate(${-area.scrollLeft}px, ${-area.scrollTop}px)`; };
      // The columns a line takes, a tab going on to the next multiple of 4.
      const columns = (line) => [...line].reduce((n, ch) => (ch === "\t" ? n + 4 - (n % 4) : n + 1), 0);
      const go = (n) => {
        const before = area.value.split("\n").slice(0, n - 1).join("\n").length + (n > 1 ? 1 : 0);
        area.focus();
        area.setSelectionRange(before, before + (area.value.split("\n")[n - 1] || "").length);
        area.scrollTop = Math.max(0, (n - 4) * LINE);
      };
      const tell = (problems) => {
        const text = area.value.split("\n");
        const each = new Map();
        for (const p of problems.filter((p) => p.line)) each.set(p.line, [...(each.get(p.line) || []), p.message]);
        fill(marks, [...each].map(([n, messages]) => el("div", { class: "access-mark", style: `top:${(n - 1) * LINE}px` },
          el("span", { style: `margin-left:${columns(text[n - 1] || "") + 2}ch` }, "\u26a0 " + messages.join("; ")))));
        area.setAttribute("aria-invalid", String(problems.length > 0));
        fill(said, problems.length ? [el("p", { class: "error small" }, problems.length === 1 ? "The shape cannot be saved:" : `The shape cannot be saved, for ${problems.length} reasons:`),
          el("ul", {}, problems.map((p) => el("li", {}, p.line ? el("button", { type: "button", class: "btn small", onclick: () => go(p.line) }, "Line " + p.line) : null, " " + p.message)))] : []);
        follow();
      };
      let waiting = 0, asked = 0;
      const check = async () => {
        const mine = ++asked;
        if (!state.id || !state.turtle.trim()) { tell([]); return; }
        try {
          const r = await ui.api("POST", `/$/access/datasets/${ds}/check`, { body: JSON.stringify({ id: state.id, turtle: state.turtle, kind: state.kind, policy: state.policy }), type: "application/json" });
          if (mine === asked) tell(r.problems);
        } catch (e) { if (mine === asked) { tell([]); fill(said, el("p", { class: "muted small" }, "The shape cannot be checked now: " + e.message)); } }
      };
      area.addEventListener("scroll", follow);
      area.addEventListener("input", () => {
        state.turtle = area.value;
        state.edited = true;
        // What was said of the text before this key may no longer hold where it stands.
        asked++;
        fill(marks);
        clearTimeout(waiting);
        waiting = setTimeout(check, 300);
      });
      if (state.edited) check();
      return el("div", {}, el("div", { class: "access-editor" }, area, marks), said);
    };
    /** Draws the builder, or the questions of a template; `focus`: the control to go to. */
    const drawBuilder = (focus) => {
      if (state.template) { drawTemplate(focus); return; }
      regenerate();
      fill(datalist, props.map((p) => el("option", { value: p.path }, `${short(p.path)} (${p.uses})`)));
      const kind = RULES().KINDS.find((k) => k.kind === state.kind);
      // A condition of `list` (the "all of" conditions or an "any of" group), named `name`.
      // Changing a property or a value lets the data say again how to write the value.
      const setValue = (c) => (v) => { c.value = v; delete c.valueKind; drawBuilder(); };
      const valueField = (c, label) => {
        if (c.op === "in") return el("textarea", { rows: 2, placeholder: "values, one a line", "aria-label": label + "s", onchange: (e) => setValue(c)(e.target.value) }, c.value || "");
        if (c.op === "node") return select(label, c.value || "", shapeOptions(c.value), setValue(c));
        return el("input", { type: "text", value: c.value || "", placeholder: c.op === "pattern" ? "a regular expression, such as ^BE" : "value (an IRI or text)", "aria-label": label, onchange: (e) => setValue(c)(e.target.value) });
      };
      const conditionRow = (list, name) => (c, i) => el("div", { class: "access-row" },
        el("input", { type: "text", list: "access-row-props", value: c.path.join(" / "), placeholder: "property IRI (a / b, with spaces, for a path; ^a for a backwards)", "aria-label": `${name}condition ${i + 1}: property`,
          onchange: (e) => { c.path = e.target.value.split(/\s+/).filter((x) => x && x !== "/"); delete c.valueKind; drawBuilder(); } }),
        select(`${name}condition ${i + 1}: test`, c.op, RULES().OPS.map((o) => [o.op, o.label]), (v) => { c.op = v; drawBuilder(); }),
        RULES().OPS.find((o) => o.op === c.op).value ? valueField(c, `${name}condition ${i + 1}: value`) : null,
        el("button", { type: "button", class: "btn small", "aria-label": `Remove ${name}condition ${i + 1}`, onclick: () => { list.splice(i, 1); drawBuilder(); } }, "Remove"));
      const fresh = () => ({ path: [], op: "agent", value: "" });
      const conditions = () => [
        el("fieldset", { class: "access-group" }, el("legend", {}, "All of these"),
          state.conditions.map(conditionRow(state.conditions, "")),
          el("button", { type: "button", class: "btn small", onclick: () => { state.conditions.push(fresh()); drawBuilder(); } }, "Add condition")),
        ...state.anyOf.map((group, g) => el("fieldset", { class: "access-group" }, el("legend", {}, `Any of these (group ${g + 1})`),
          group.length ? group.map(conditionRow(group, `group ${g + 1} `)) : el("p", { class: "error small", role: "alert" }, 'An "any of" group needs a condition.'),
          el("div", { class: "access-row" },
            el("button", { type: "button", class: "btn small", onclick: () => { group.push(fresh()); drawBuilder(); } }, "Add condition to this group"),
            el("button", { type: "button", class: "btn small", onclick: () => { state.anyOf.splice(g, 1); drawBuilder(); } }, "Remove group")))),
        state.noneOf.length ? el("fieldset", { class: "access-group" }, el("legend", {}, "None of these"),
          state.noneOf.map(conditionRow(state.noneOf, "none of ")),
          el("button", { type: "button", class: "btn small", onclick: () => { state.noneOf.push(fresh()); drawBuilder(); } }, "Add condition that must not hold")) : null,
        state.nodes.length ? el("fieldset", { class: "access-group" }, el("legend", {}, "Also meets these shapes"),
          state.nodes.map((n, i) => el("div", { class: "access-row" },
            select(`shape ${i + 1}`, n, shapeOptions(n), (v) => { state.nodes[i] = v; drawBuilder(); }),
            el("button", { type: "button", class: "btn small", "aria-label": `Remove shape ${i + 1}`, onclick: () => { state.nodes.splice(i, 1); drawBuilder(); } }, "Remove")))) : null,
        el("div", { class: "access-row" },
          el("button", { type: "button", class: "btn small", onclick: () => { state.anyOf.push([fresh()]); drawBuilder(); } }, 'Add an "any of" group'),
          state.noneOf.length ? null : el("button", { type: "button", class: "btn small", onclick: () => { state.noneOf.push(fresh()); drawBuilder(); } }, 'Add a "none of" group'),
          offered.shapes.some((s) => s.id !== state.id) ? el("button", { type: "button", class: "btn small", onclick: () => { state.nodes.push(""); drawBuilder(); } }, "Add another shape to meet") : null),
      ];
      // The policy file's other shapes, for "meets the shape"; `now` may be one it lost.
      const shapeOptions = (now) => {
        const others = offered.shapes.filter((s) => s.id !== state.id).map((s) => [s.id, s.label || short(s.id)]);
        if (now && !others.some(([id]) => id === now)) others.push([now, short(now)]);
        return [["", "choose a shape"], ...others];
      };
      const p = policyOf();
      const readsNothing = p && !p.readAllGraphs && !p.writeAllGraphs && !p.readGraphs.length && !p.writeGraphs.length;
      const looseNote = () => {
        const c = RULES().passesWithoutValue(state);
        const n = RULES().failsWithoutValue(state);
        const words = (x) => [short(x.path[x.path.length - 1]), RULES().OPS.find((o) => o.op === x.op).label];
        return [
          c ? el("p", { class: "access-about small", role: "note" }, `A resource with no ${words(c)[0]} at all also meets "${words(c)[1]}". To leave those out, add the condition "has a value" under "All of these".`) : null,
          n ? el("p", { class: "access-about small", role: "note" }, `"${words(n)[1]}" also holds for a resource with no ${words(n)[0]} at all, so "None of these" leaves those out too.`) : null];
      };
      fill(builder,
        starts(),
        state.filled ? el("p", { class: "access-about", role: "status" }, `Filled in from "${state.filled}". Check the rule, preview it for a caller, then save it.`,
          readsNothing ? " The policy reads no graph yet: choose what it reads in the table above." : "") : null,
        el("div", { class: "access-row" },
          el("label", {}, "Rule ", select("Rule", state.kind, RULES().KINDS.map((k) => [k.kind, RULES().nativeRule(k.kind, offered.nativeTerms) ? `${k.label} (TripleTrail only)` : k.label]), (v) => { state.kind = v; if (!state.editing && !state.copy) state.id = ""; drawBuilder(); }))),
        el("p", { class: "muted small" }, kind.help),
        nativeMarks([RULES().nativeRule(state.kind, offered.nativeTerms)].filter(Boolean)),
        el("div", { class: "access-row" },
          el("span", {}, "Shape: ", el("strong", { class: "access-shape", title: state.existing || (state.copy && state.copy.shape) || state.editing || "" }, state.existing ? (shapeOf(state.existing) || {}).label || short(state.existing)
            : state.copy ? `a copy of ${nameOf(state.copy.shape)}` : state.editing ? `${short(state.editing)}, changed here` : "a new shape, built here")),
          state.existing && (shapeOf(state.existing) || {}).form && editable ? el("button", { type: "button", class: "btn small", onclick: () => openInBuilder(shapeOf(state.existing), state.kind) }, "Open in the builder") : null,
          state.existing || state.copy ? el("button", { type: "button", class: "btn small", onclick: () => pick({}) }, "Build a new shape instead")
            : state.editing && !state.edited ? el("button", { type: "button", class: "btn small", onclick: () => { Object.assign(state, { id: "", editing: "", from: null }); drawBuilder(); } }, "Save as a new shape instead") : null),
        picker(),
        state.editing && !state.existing ? el("p", { class: "muted small", role: "note" },
          `Saving rewrites the shape ${short(state.editing)} for every rule that uses it (${((shapeOf(state.editing) || {}).usedBy || []).length}).`) : null,
        state.existing ? el("pre", { class: "access-turtle" }, (shapeOf(state.existing) || {}).turtle || "") : state.copy ? copyView() : [
          state.textOnly ? el("p", { class: "access-about", role: "note" }, "The builder has no form for all of this shape, so it opens as Turtle and is saved as you leave it.") : el("div", { class: "access-row" }, el("label", {}, state.kind === "hideProperties" ? "On resources of " : "Resources of ",
            select("Class", state.byNodes ? NODES : state.target, [["", state.kind === "hideProperties" ? "every class" : "choose a class"], ...classOptions(), [NODES, "only the resources I name"]],
              async (v) => { state.byNodes = v === NODES; state.target = state.byNodes ? "" : v; if (!state.byNodes) state.targetNodes = []; if (!state.editing) state.id = ""; await loadProps(); drawBuilder("Class"); }))),
          state.byNodes && !state.textOnly ? el("div", {}, el("p", { class: "muted small" }, "The resources the rule is about, one IRI a line. All others are not touched by it:"),
            el("textarea", { rows: 3, "aria-label": "Resources the rule is about", placeholder: "http://example.org/id/1", onchange: (e) => { state.targetNodes = lines(e.target.value); drawBuilder(); } }, state.targetNodes.join("\n"))) : null,
          state.textOnly ? null : state.kind === "hideProperties"
            ? el("div", {}, el("p", { class: "muted small" }, "Properties to hide, one a line:"),
              el("textarea", { rows: 3, "aria-label": "Properties to hide", placeholder: props.slice(0, 3).map((p) => p.path).join("\n") || "http://example.org/phone",
                onchange: (e) => { state.properties = e.target.value.split("\n").map((x) => x.trim()).filter(Boolean); drawBuilder(); } }, state.properties.join("\n")))
            : el("div", {}, el("p", { class: "muted small" }, `${state.kind === "visibleIf" ? "Shown" : "Editable"} when all of the first conditions hold and, in each "any of" group, one of its conditions or more${state.noneOf.length ? ', and none of those under "None of these"' : ""}:`),
              conditions(), ...looseNote()),
          el("details", { open: state.edited }, el("summary", {}, "Turtle"),
            state.textOnly ? null : el("p", { class: "muted small" }, "The shape as it will be saved. Editing it here stops the builder from writing it."),
            turtleView(),
            state.edited && !state.textOnly ? el("button", { type: "button", class: "btn small", onclick: () => { state.edited = false; drawBuilder(); } }, "Go back to the builder") : null),
          state.error ? el("p", { class: "muted small", role: "status" }, state.error) : null,
        ],
        el("div", { class: "access-row" }, el("span", {}, "Preview as "), agentInput, groupsInput,
          el("button", { type: "button", class: "btn", onclick: preview, disabled: !state.existing && !state.turtle }, "Preview")),
        result,
        el("div", { class: "access-row" }, el("button", { type: "button", class: "btn primary", onclick: save, disabled: !editable || (!state.existing && !state.turtle) || !state.policy }, "Save rule")));
      refocus(focus);
    };
    const draw = () => {
      fill(box,
        el("h3", { id: "access-rows-h" }, "Row rules"),
        el("p", { class: "muted" }, "Rules that hide resources or properties from the callers of a policy, or let them change only some resources. Each rule is a SHACL shape in the policy file, which the Shapes and describe pages read too."),
        !licence.editable ? el("p", { class: "access-warning", role: "note" }, licence.reason || "Changing row rules needs a TripleTrail Enterprise licence that covers row-policies.") : null,
        list(),
        policies.some((p) => p.id) ? el("details", { open: state.open, ontoggle: (e) => { state.open = e.target.open; } }, el("summary", {}, "Add or change a row rule"), datalist, builder) : null);
      drawBuilder();
    };
    callerFromPolicy();
    draw();
    /** A policy added on the page: the builder offers it, and opens with `template` if given. */
    const added = (p, template) => {
      if (template) {
        Object.assign(state, { policy: p.id, open: true, target: "" });
        props = [];
        startTemplate(template);
      } else if (!policyOf()) state.policy = p.id;
      callerFromPolicy();
      draw();
      if (template) { builder.scrollIntoView({ block: "nearest" }); refocus("Class"); }
    };
    return { box, added };
  }

  /** The page of a server without access control: what it is, and how to turn it on. */
  function off() {
    return [
      el("h2", {}, "Access"),
      el("div", { class: "card empty-state access-off", id: "access-off" },
        el("h3", {}, "Access control is off"),
        el("p", { class: "muted" }, "This server was started without an access configuration, so there is nothing to show here. With one, callers get API keys " +
          "or a sign-in, in groups, and policies say per dataset and per graph who may read and who may write: these pages show and change them."),
        el("p", { class: "muted" }, "To turn it on, start the server with ", el("code", {}, "--auth-config"), " and a configuration file, as ",
          el("a", { href: guide(), target: "_blank", rel: "noopener" }, "the guide's chapter on access control"), " shows.")),
    ];
  }

  async function render(shared, args) {
    ui = shared;
    try {
      if (args[0]) await matrix(decodeURIComponent(args[0]));
      else await overview();
    } catch (e) {
      // A server started without --auth-config answers 404 here: a normal setup, not a
      // failure (#1190).
      if (e.status === 404 && /not configured/i.test(e.message || "")) { fill(page(), off()); return; }
      fill(page(), el("h2", {}, "Access"), el("p", { class: "page-intro muted", id: "access-intro" }, guideLink()), el("p", { class: "error" }, e.status === 403 ? "The access pages need the group tripletrail:admin." :
        e.status === 404 ? e.message : "The access pages could not be loaded: " + e.message));
    }
  }
  return { render };
})();
