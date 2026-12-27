// Row rule shapes from a form (enterprise#8): the Access page's builder turns a class and a
// list of conditions into the Turtle of a SHACL node shape, using only the subset of SHACL that
// sparql-guard's row rules accept, so a saved rule always loads. Plain functions with no page
// state: `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
//
// A rule: { kind: "visibleIf" | "editableIf" | "hideProperties", id (the shape's IRI), target
// (a class IRI, or "" for every resource, hideProperties only), conditions: [{ path: [IRI…]
// (a sequence path when longer than one; `^IRI` is a step taken backwards), op, value,
// valueKind? }], anyOf: [[condition…]…], noneOf?: [condition…], nodes?: [shape IRI…],
// targetNodes?: [IRI…] (in place of a class), properties: [IRI…] (hideProperties) }. A resource
// meets the rule when it meets every condition and shape of `nodes`, in each "any of" group
// (sh:or, enterprise#119) one condition or more, and no condition of `noneOf` (sh:not).
//
// Operators: "agent" (the value is the requesting user: sg:requestingAgent), "equals" (one
// value), "in" (values separated by commas or new lines), "upTo" (a date, number or text that
// is at most the value), "from" (at least), "below" and "above" (without the value itself),
// "pattern" (a regular expression finds a match), "node" (every value meets a shape of the
// policy file), "exists", "absent". `valueKind` says how to write the value, as the
// server reads it from a saved shape: "iri", "literal" (a number or boolean as written, else
// text), "string" (always text, for codes such as "25", #901), "date" or "dateTime"; without
// it the data's word (`kinds`) or the value's look decides.
"use strict";

(function (root) {
  const SG = "https://matdata.eu/ns/sparql-guard#";

  const KINDS = [
    { kind: "visibleIf", label: "Show only when", help: "Callers under the policy see a resource of the class only when it meets every condition. The others are hidden, as subject and as object." },
    { kind: "editableIf", label: "Edit only when", help: "Callers under the policy may change a resource of the class only when it meets every condition, before and after the change. Nothing is hidden." },
    { kind: "hideProperties", label: "Hide these properties", help: "Callers under the policy do not see these properties: on the class's resources, or on every resource when no class is chosen." },
  ];
  const OPS = [
    { op: "agent", label: "is the requesting user", value: false },
    { op: "equals", label: "is", value: true },
    // `loose`: SHACL lets a resource with no value for the property pass too.
    { op: "in", label: "is one of", value: true, loose: true },
    { op: "upTo", label: "is at most, or on or before", value: true, loose: true },
    { op: "from", label: "is at least, or on or after", value: true, loose: true },
    { op: "below", label: "is less than, or before", value: true, loose: true },
    { op: "above", label: "is more than, or after", value: true, loose: true },
    { op: "pattern", label: "matches the pattern", value: true, loose: true },
    { op: "node", label: "meets the shape", value: true, loose: true },
    { op: "exists", label: "has a value", value: false },
    { op: "absent", label: "has no value", value: false },
  ];

  const isIri = (v) => /^[a-z][a-z0-9+.-]*:[^\s<>"{}|\\^`]*$/i.test(v);
  const iri = (v) => {
    if (!isIri(v)) throw new Error(`Not an IRI: ${v}`);
    return `<${v}>`;
  };
  /** A literal in Turtle: a number or boolean as written, else a string. */
  const literal = (v) => {
    if (/^(true|false)$/.test(v) || /^[+-]?\d+(\.\d+)?$/.test(v)) return v;
    return JSON.stringify(v);
  };
  const XSD = "http://www.w3.org/2001/XMLSchema#";
  const ZONE = "(Z|[+-]\\d\\d:\\d\\d)?";
  const DAY = /^\d{4}-\d\d-\d\d$/;
  const DATE = new RegExp(`^\\d{4}-\\d\\d-\\d\\d${ZONE}$`);
  const DATE_TIME = new RegExp(`^\\d{4}-\\d\\d-\\d\\dT\\d\\d:\\d\\d:\\d\\d(\\.\\d+)?${ZONE}$`);
  /** A date, or a date and time; a day on its own is its first moment in UTC. */
  const dated = (v, kind) => {
    if (kind === "dateTime" && DAY.test(v)) v += "T00:00:00Z";
    if (!(kind === "date" ? DATE : DATE_TIME).test(v)) throw new Error(`Not a date, as 2027-01-31: ${v}`);
    return `"${v}"^^<${XSD}${kind}>`;
  };
  /** A value: an IRI when `kind` says so or when it looks like one, else a literal. */
  const value = (v, kind) => {
    v = String(v).trim();
    if (kind === "string") return JSON.stringify(v);
    if (kind === "literal") return literal(v);
    if (kind === "date" || kind === "dateTime") return dated(v, kind);
    if (kind === "iri") return iri(v);
    // Without the data's word: web and urn IRIs are IRIs, the rest text.
    return isIri(v) && /^(https?|urn):/i.test(v) ? iri(v) : literal(v);
  };
  const values = (text) => String(text).split(/[\n,]/).map((v) => v.trim()).filter(Boolean);

  function path(p) {
    const steps = (Array.isArray(p) ? p : [p]).map((s) => String(s).trim()).filter(Boolean);
    if (!steps.length) throw new Error("A condition needs a property");
    const step = (s) => (s.startsWith("^") ? `[ sh:inversePath ${iri(s.slice(1))} ]` : iri(s));
    return steps.length === 1 ? step(steps[0]) : `( ${steps.map(step).join(" ")} )`;
  }

  function condition(c, kinds) {
    const kind = c.valueKind || (kinds ? kinds(c.path) : undefined);
    const p = `sh:path ${path(c.path)}`;
    switch (c.op) {
      case "agent": return `[ ${p} ; sh:hasValue sg:requestingAgent ]`;
      case "equals": {
        if (String(c.value ?? "").trim() === "") throw new Error("A condition needs a value");
        return `[ ${p} ; sh:hasValue ${value(c.value, kind)} ]`;
      }
      case "in": {
        const vs = values(c.value ?? "");
        if (!vs.length) throw new Error("A condition needs one value or more");
        return `[ ${p} ; sh:in ( ${vs.map((v) => value(v, kind)).join(" ")} ) ]`;
      }
      case "upTo":
      case "from":
      case "below":
      case "above": {
        const v = String(c.value ?? "").trim();
        if (v === "") throw new Error("A condition needs a value");
        if (kind === "iri") throw new Error("Only a date, a number or text can be more or less than a value");
        // What looks like a date is one, unless the data or the saved shape says otherwise.
        const bound = { upTo: "sh:maxInclusive", from: "sh:minInclusive", below: "sh:maxExclusive", above: "sh:minExclusive" }[c.op];
        // A whole day, compared with dates and times: "up to" and "after" it go by its last
        // moment, "from" and "before" it by its first, in UTC.
        if (kind === "dateTime" && DAY.test(v) && (c.op === "upTo" || c.op === "above")) return `[ ${p} ; ${bound} ${value(v + "T23:59:59.999999Z", kind)} ]`;
        const guess = !c.valueKind && (!kind || kind === "literal") && DATE.test(v);
        return `[ ${p} ; ${bound} ${value(v, guess ? "date" : kind || "literal")} ]`;
      }
      case "pattern": {
        const v = String(c.value ?? "").trim();
        if (v === "") throw new Error("A condition needs a pattern");
        return `[ ${p} ; sh:pattern ${JSON.stringify(v)} ]`;
      }
      case "node": {
        const v = String(c.value ?? "").trim();
        if (v === "") throw new Error("Choose the shape that the values meet");
        return `[ ${p} ; sh:node ${iri(v)} ]`;
      }
      case "exists": return `[ ${p} ; sh:minCount 1 ]`;
      case "absent": return `[ ${p} ; sh:maxCount 0 ]`;
      default: throw new Error(`Unknown condition ${c.op}`);
    }
  }

  /**
   * The Turtle of a rule's shape, with the prefixes it uses. `kinds(path)` may say whether a
   * property's values are "iri", "literal" or "string" (text, from the data), to write a value
   * right.
   */
  function turtle(rule, kinds) {
    const lines = [];
    const nodes = (rule.targetNodes || []).filter(Boolean);
    // Asked for by name but none named: never a rule about every resource.
    if (rule.byNodes && !nodes.length) throw new Error("Name the resources the rule is about");
    if (rule.target) lines.push(`sh:targetClass ${iri(rule.target)}`);
    else if (nodes.length) lines.push(`sh:targetNode ${nodes.map(iri).join(", ")}`);
    else if (rule.kind !== "hideProperties") throw new Error("Choose the class or the resources the rule is about");
    if (rule.kind === "hideProperties") {
      const props = (rule.properties || []).filter(Boolean);
      if (!props.length) throw new Error("Choose the properties to hide");
      for (const p of props) lines.push(`sh:property [ sh:path ${iri(p)} ]`);
    } else {
      const conditions = rule.conditions || [];
      const groups = rule.anyOf || [];
      const none = rule.noneOf || [];
      const shapes = rule.nodes || [];
      if (shapes.some((s) => !s)) throw new Error("Choose the shape that a resource must also meet");
      if (!conditions.length && !groups.length && !none.length && !shapes.length) throw new Error("Add a condition");
      for (const c of conditions) lines.push(`sh:property ${condition(c, kinds)}`);
      // An "any of" group: each condition a node shape of the sh:or list, as sparql-guard
      // writes them (`sh:or ( [ sh:property … ] [ sh:property … ] )`).
      for (const group of groups) {
        if (!group.length) throw new Error('An "any of" group needs a condition');
        lines.push(`sh:or ( ${group.map((c) => `[ sh:property ${condition(c, kinds)} ]`).join(" ")} )`);
      }
      for (const c of none) lines.push(`sh:not [ sh:property ${condition(c, kinds)} ]`);
      for (const s of shapes) lines.push(`sh:node ${iri(s)}`);
    }
    const head = `@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix sg: <${SG}> .\n\n${iri(rule.id)} a sh:NodeShape`;
    return `${head} ;\n    ${lines.join(" ;\n    ")} .\n`;
  }

  /** A shape IRI for a new rule of `dataset` about `target`. */
  function shapeId(dataset, kind, target, taken) {
    const slug = (s) => String(s || "all").replace(/^.*[/#:]/, "").replace(/[^A-Za-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "all";
    const base = `urn:tripletrail:access:${encodeURIComponent(dataset)}:shape:${kind}-${slug(target)}`;
    let id = base;
    for (let n = 2; taken && taken.includes(id); n++) id = `${base}-${n}`;
    return id;
  }

  /** A policy's rules with `rule` (`{rule: "sg:…", shape}`) added, once. */
  function withRule(rules, rule) {
    const list = (rules || []).filter((r) => !(r.rule === rule.rule && r.shape === rule.shape));
    return [...list, rule];
  }
  /** A policy's rules without `rule`. */
  const withoutRule = (rules, rule) => (rules || []).filter((r) => !(r.rule === rule.rule && r.shape === rule.shape));

  /** The native-only entry (enterprise#120) of a rule kind ("editableIf"), if it is one, from
   *  `list`: the server's `nativeTerms` (ui/native-terms.json), `{term, label, reason}`. */
  const nativeRule = (kind, list) => (list || []).find((t) => t.term === SG + kind);

  /** How to write a value of a property as the data has it, for `turtle()`'s `kinds`: one of
   *  the server's `properties` (`{path, kind, datatype}`). Text stays text, even "25" (#901),
   *  and a date a date. */
  const valueKind = (property) => {
    const p = property || {};
    const own = ["string", "date", "dateTime"].find((k) => p.datatype === XSD + k);
    return p.kind === "literal" && own ? own : p.kind;
  };

  // ---------- templates (enterprise#329) ----------
  // A template makes an ordinary rule from a class, a property and values. `asks` says what
  // the page asks besides the class: "property" alone, its "values", the "properties" to hide,
  // or a "date". `fits` picks the properties of the data that can play the part, `likely` those
  // whose name says so, which the page offers first.
  const TYPE = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
  const isDated = (p) => p.kind === "literal" && (p.datatype === XSD + "date" || p.datatype === XSD + "dateTime");
  const TEMPLATES = [
    { id: "own", label: "Own records", asks: "property", property: "Property that names the user",
      about: "Callers see the resources of a class that name them, for example as owner. All others of the class are hidden.",
      fits: (p) => p.kind === "iri", likely: /owner|creator|author|assign|user|account|manager|contact|responsible/i },
    { id: "area", label: "By organisation or region", asks: "values", property: "Property with the organisation or region",
      about: "Callers see the resources of the organisations or regions that you choose, whichever others they also name. All others of the class are hidden, also those that name none.",
      fits: (p) => p.kind !== "blank" && !isDated(p), likely: /organi[sz]ation|region|area|country|department|unit|team|operator|manager|district|zone/i },
    { id: "status", label: "By status", asks: "values", property: "Property with the status",
      about: "Callers see the resources with one of the statuses that you choose, whichever others they also have. All others of the class are hidden, also those without a status.",
      fits: (p) => p.kind !== "blank" && !isDated(p), likely: /status|state|phase|stage|published/i },
    { id: "personal", label: "Hide personal data", asks: "properties",
      about: "Callers see the resources, without the properties that you choose, such as a phone number.",
      fits: () => true, likely: /phone|mobile|mail|birth|address|salary|national|passport|gender|(first|last|given|family|full)_?name/i },
    { id: "embargo", label: "Embargo until a date", asks: "date", property: "Property with the release date",
      about: "Callers see the resources whose release date is on or before the day that you give (a date and time: before the end of that day, in UTC). Later ones are hidden, also those without a date. The day does not move by itself: change the rule to show more.",
      fits: isDated, likely: /embargo|release|publi|available|valid|issued|date/i },
  ];
  const template = (id) => TEMPLATES.find((t) => t.id === id);
  const localName = (path) => String(path).replace(/^.*[/#:]/, "");

  /** The properties of the data that fit template `id`, `{...property, likely}`: likely ones
   *  first, else in the order given (most used first). */
  function suggested(id, properties) {
    const t = template(id);
    const all = (properties || []).filter((p) => p.path !== TYPE && t.fits(p)).map((p) => ({ ...p, likely: t.likely.test(localName(p.path)) }));
    return [...all.filter((p) => p.likely), ...all.filter((p) => !p.likely)];
  }

  /** The builder's fields of template `id`, filled in: `{kind, target, conditions, anyOf,
   *  properties}`. `given`: `{target, path: [IRI…], values: […], properties: […], date}`. */
  function fromTemplate(id, given) {
    const t = template(id);
    const rule = { kind: t.asks === "properties" ? "hideProperties" : "visibleIf", target: given.target || "", conditions: [], anyOf: [], properties: [] };
    const missing = (what) => { throw new Error(what); };
    if (t.asks === "properties") {
      rule.properties = [...new Set((given.properties || []).map((p) => p.trim()).filter(Boolean))];
      if (!rule.properties.length) missing("Choose the properties to hide");
      return rule;
    }
    if (!rule.target) missing("Choose the class the rule is about");
    const path = (given.path || []).filter(Boolean);
    if (!path.length) missing("Choose a property");
    const about = (op, v) => ({ path: [...path], op, ...(v === undefined ? {} : { value: v }) });
    if (t.asks === "property") rule.conditions = [about("agent")];
    else if (t.asks === "date") {
      if (!given.date) missing("Choose a date");
      // SHACL lets a resource without a value pass sh:maxInclusive, so it also asks for a value:
      // a template never shows what its text says is hidden.
      rule.conditions = [about("exists"), about("upTo", given.date)];
    } else {
      const vs = [...new Set((given.values || []).map((v) => v.trim()).filter(Boolean))];
      if (!vs.length) missing("Choose one value or more");
      if (vs.length === 1) rule.conditions = [about("equals", vs[0])];
      // One of the values is enough, whatever others the resource has: "is one of" (sh:in) would
      // ask it of every value.
      else rule.anyOf = [vs.map((v) => about("equals", v))];
    }
    return rule;
  }

  /** The first condition of `rule` that a resource without a value for its property passes,
   *  with no "has a value" beside it, or undefined. */
  function passesWithoutValue(rule) {
    const loose = (c) => OPS.some((o) => o.op === c.op && o.loose);
    const asked = (list, c) => list.some((x) => ["exists", "equals", "agent"].includes(x.op) && x.path.join(" ") === c.path.join(" "));
    const all = rule.conditions || [];
    return [...all, ...(rule.anyOf || []).flat()].find((c) => c.path.length && loose(c) && !asked(all, c));
  }

  /** The first "none of" condition that holds for a resource without a value for its property,
   *  which the rule so leaves out, or undefined. */
  const failsWithoutValue = (rule) => (rule.noneOf || []).find((c) => c.path.length && OPS.some((o) => o.op === c.op && o.loose));

  const api = { failsWithoutValue, KINDS, OPS, TEMPLATES, turtle, shapeId, withRule, withoutRule, isIri, nativeRule, valueKind, suggested, fromTemplate, passesWithoutValue };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailRowRules = api;
})(typeof window !== "undefined" ? window : globalThis);
