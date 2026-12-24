// "Near another class" (#1678), the part of the Search page's Where facet that keeps the results
// within a distance of the resources of another class, or of others of their own, which have
// filters of their own: the model's `near`, `{ class, dist, where }`, as the server takes it. An
// ES module, which builder.js imports; what is above the facet needs no browser, so node tests it.
import { metres, distance, BAD_DISTANCE, DEFAULT_DIST } from "./search-where.js";

/** A `near` from a link or a saved search, or undefined when it is none the page can use. A class
 *  the dataset has no more is kept: the search then says so, rather than finding more. */
function read(near) {
  if (!near || typeof near !== "object" || typeof near.class !== "string" || !near.class) return undefined;
  const dist = near.dist == null ? null : distance(near.dist);
  if (dist == null) return undefined;
  return { class: near.class, dist, where: Array.isArray(near.where) ? near.where.filter((w) => w && typeof w === "object") : [] };
}

/** A title inside a sentence: "Level crossing" gives "level crossing", while a name that is no
 *  words ("OP", "LevelCrossing") stays as it is. */
const lower = (title) => (/^\p{Lu}(?!\p{Lu})/u.test(title) && !/^\S*\p{Ll}\p{Lu}/u.test(title) ? title[0].toLowerCase() + title.slice(1) : title);

/** A name with its article: "a level crossing", "an OP". */
const one = (name) => (/^[aeiou]/i.test(name) ? "an " : "a ") + name;

/** The filter as its chip reads: "within 50 m of a level crossing whose status is open". `title`
 *  is the other class's, `own` says that it is the search's own class, and `conditions` are the
 *  other class's as the chips say them. */
function sentence(near, title, own, conditions) {
  const name = lower(title);
  return `within ${metres(near.dist)} of ${own ? "another " + name : one(name)}` + (conditions.length ? " whose " + conditions.map(lower).join(" and ") : "");
}

/** What the server's error about the other class means to the reader, or null when `e` is about
 *  something else: the class is gone (or not theirs to read), or too much is near it. The server's
 *  messages are matched by their text: rest/search.rs and near.rs say so where they are written. */
function wrong(e, near, title) {
  if (!near) return null;
  if (e.status === 400 && /^near: no class /.test(e.message)) return `There is no ${title} to be near: the class may be gone, or you may not read it.`;
  if (e.status === 503 && /near another than its memory/.test(e.message)) return `Too many results are near ${one(lower(title))} to list them: give a smaller distance, or an area as well.`;
  return null;
}

// ---------- the facet's part (browser only) ----------
/** The distance the next class is given with, kept while the page is open. */
let nextDist = DEFAULT_DIST;

/**
 * The part's body. `ctx`: `{ el, classes, own, get, set(near), filters(), count(), both() }`:
 * `classes` are those with a geometry and `own` is the id of the search's; `get` and `set` the
 * model's near; `filters` draws the facets of its class; `count` promises how many resources they
 * leave; `both` says in words what holds together with an area ("" without one).
 */
function body({ el, classes, own, get, set, filters, count, both }) {
  let asked = 0;
  const title = (id) => (classes.find((c) => c.id === id) || { title: id }).title;
  const wrongDist = el("p", { class: "error small sb-where-wrong", id: "sb-near-wrong", role: "alert" });
  const say = (message) => {
    wrongDist.textContent = message;
    if (message) far.setAttribute("aria-invalid", "true"); else far.removeAttribute("aria-invalid");
  };
  const pick = el("select", { id: "sb-near-class", onchange: () => {
    set(pick.value ? { class: pick.value, dist: nextDist, where: [] } : undefined);
    draw();
  } });
  const far = el("input", { type: "text", id: "sb-near-dist", class: "sb-range", inputmode: "decimal", autocomplete: "off", "aria-describedby": "sb-near-wrong",
    onchange: () => {
      const d = distance(far.value);
      if (d == null) { say(BAD_DISTANCE); return; }
      nextDist = d;
      set({ ...get(), dist: d });
      sync();
    } });
  const farRow = el("div", { class: "sb-where-row" }, el("label", { for: "sb-near-dist" }, "Metres away"), far);
  const mine = el("div", { class: "sb-near-filters", role: "group" });
  const status = el("p", { class: "muted small sb-near-now", id: "sb-near-count", role: "status" });
  const together = el("p", { class: "small sb-near-now", id: "sb-near-both" });
  /** Shows the distance, what holds together and how many of the other class there are. */
  async function sync() {
    const near = get();
    say("");
    far.value = near ? String(near.dist) : "";
    together.textContent = near ? both() : "";
    together.hidden = !together.textContent;
    status.hidden = !near;
    const turn = ++asked;
    if (!near) { status.textContent = ""; return; }
    status.textContent = `Counting ${title(near.class)}…`;
    const n = await count();
    if (turn !== asked) return;
    status.textContent = n == null ? "" : n ? `Near any of ${n.toLocaleString("en")} ${title(near.class)}.` : `No ${title(near.class)} matches these filters, so nothing is near one.`;
    status.hidden = !status.textContent;
  }
  /** Draws the part for the class there is, with its facets. */
  function draw() {
    const near = get();
    const gone = near && !classes.some((c) => c.id === near.class);
    pick.replaceChildren(el("option", { value: "" }, "Any place"),
      ...(gone ? [el("option", { value: near.class }, near.class + " (not here)")] : []),
      ...classes.map((c) => el("option", { value: c.id }, c.id === own ? "Another " + c.title : c.title)));
    pick.value = near ? near.class : "";
    farRow.hidden = mine.hidden = !near;
    if (near) mine.setAttribute("aria-label", "Filters of " + title(near.class));
    mine.replaceChildren(...(near && !gone ? filters() : []));
    sync();
  }
  draw();
  const element = el("fieldset", { class: "sb-near", id: "sb-near" }, el("legend", {}, "Near another class"),
    el("div", { class: "sb-where-row" }, el("label", { for: "sb-near-class" }, "Class"), pick), farRow, wrongDist, mine, status, together);
  return { element, sync };
}

export { read, sentence, wrong, lower, one, body };
