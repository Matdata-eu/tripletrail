// The text the tools show (#41): one table of user-facing strings, English only for now, so
// that another language is another table. `t(key, values)` gives the string of `key` with its
// `{name}` placeholders filled from `values`; a key the table lacks shows as itself, so a
// missing string is seen, not hidden. `ui/test/modules.test.js` checks that every key a tool
// asks for is here and every key here is asked for.
const EN = {
  "query.matguiFailed": "MatGUI could not be loaded from {url}",
  "query.updateSucceeded": "Update succeeded.",
  "query.warning": "Warning: {text}",
  "refused.one": "Nothing was written. This dataset refuses writes that break its shapes, and this one adds a violation:",
  "refused.many": "Nothing was written. This dataset refuses writes that break its shapes, and this one adds {n} violations:",
  "refused.first": "The first {shown} of {n}.",
  "refused.resource": "Resource",
  "refused.property": "Property",
  "refused.value": "Value",
  "refused.wrong": "What is wrong",
  "refused.hidden": "(one you may not read)",
  "refused.unnamed": "(without a name)",
  "refused.fails": "Breaks the shape {shape}",
  "query.workspace": "Workbench workspace {id}",
  "query.alias": "alias, ",
  "query.workspaceMode": "workspace, read-only",
  "query.noDataset": "No dataset to query yet.",
  "query.examples": "Examples…",
};

const table = EN;

function t(key, values = {}) {
  const s = Object.hasOwn(table, key) ? table[key] : key;
  return s.replace(/\{(\w+)\}/g, (m, k) => (Object.hasOwn(values, k) ? String(values[k]) : m));
}

export { t, EN };
