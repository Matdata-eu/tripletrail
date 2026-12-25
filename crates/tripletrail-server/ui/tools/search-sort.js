// What the Search page's results are sorted by (#1679): the name, a column with one value a
// result, or the distance to the search's area or its other class. The sort is the model's
// `sort`, as the server takes it: `{ key, desc }` or `{ distance: "area" | "near", desc }`. An ES
// module, which builder.js imports; it needs no browser, so node tests it.

/** What a distance is measured to: the member of the model that must be there. */
const SIDES = ["area", "near"];
const NAME = { key: "label", desc: false };

/** A sort from a link or a saved search, or undefined when it is none the page can use. */
function read(sort) {
  if (!sort || typeof sort !== "object") return undefined;
  const desc = sort.desc === true;
  if (typeof sort.key === "string") return { key: sort.key, desc };
  return SIDES.includes(sort.distance) ? { distance: sort.distance, desc } : undefined;
}

const same = (a, b) => a.key === b.key && a.distance === b.distance;

/** The model's sort, or what it falls back to when the area or the other class it measures to
 *  is gone: the sort `before` it, if its column is still there, else the name. */
function fit(model, before) {
  const { sort } = model;
  if (!sort || !sort.distance || model[sort.distance]) return sort;
  if (!before || before.distance) return undefined;
  const keys = [...(model.show || []), ...(model.where || []).flatMap((w) => w.any || [w]).map((w) => w.key), "label"];
  return keys.includes(before.key) ? before : undefined;
}

/** The sorts the menu offers, as `{ sort, title, on }`: the name, the `columns` that sort (`{ key,
 *  title }`), and the distances the model has a side for. The one in use the other way round is
 *  offered as it is. */
function choices(model, columns) {
  const now = model.sort || NAME;
  const sides = SIDES.filter((s) => model[s]);
  const nearest = (s) => sides.length < 2 ? "Nearest first" : s === "area" ? "Nearest to the place first" : "Nearest to the other class first";
  const list = [{ sort: NAME, title: "Name" },
    ...columns.map(({ key, title }) => ({ sort: { key, desc: false }, title })),
    ...sides.map((s) => ({ sort: { distance: s, desc: false }, title: nearest(s) }))];
  if (now.desc) {
    const at = list.findIndex((x) => same(x.sort, now));
    const title = now.distance ? "Farthest first" : (at < 0 ? now.key : list[at].title) + ", descending";
    list.splice(at < 0 ? list.length : at + 1, 0, { sort: now, title });
  }
  return list.map((x) => ({ ...x, on: same(x.sort, now) && x.sort.desc === !!now.desc }));
}

/** A distance in metres as a reader wants it: "350 m", "1.25 km", "12.4 km", "1,240 km". */
function distance(metres) {
  const m = Math.round(metres);
  if (m < 1000) return m + " m";
  const km = metres / 1000;
  return km.toLocaleString("en", { maximumFractionDigits: km < 10 ? 2 : km < 100 ? 1 : 0 }) + " km";
}

export { NAME, read, fit, choices, distance };
