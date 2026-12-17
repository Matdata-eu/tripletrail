// An accessibility check for the browser tests (#46): the WCAG 2.1 AA rules a page can be
// checked for by script, run in the page. Not a full audit: it finds what is missing (a
// name, a label, contrast, a visible focus), and the tests say what a person checked by hand.
//
// - 1.1.1 and 4.1.2: every image, button, link, field, select and element with a widget role
//   that is shown has an accessible name.
// - 1.3.1: a field's name is not its placeholder alone; ids are unique (labels point at them).
// - 1.4.3: shown text has a contrast of 4.5:1 with what is behind it, 3:1 when large (24 px,
//   or 18.66 px bold). Text over an image or a gradient is skipped.
// - 2.4.7: every control that takes the keyboard's focus shows it (an outline, a box shadow
//   or a border that changes).
// - 3.1.1: the page names its language.
//
// `check(page, {skip})` gives the problems found, one line each; `skip` holds selectors of
// parts not checked (a third party's widget that is checked on its own).

/** The check, as it runs in the page. */
function inPage({ skip, focus }) {
  const problems = [];
  const skipped = (e) => skip.some((s) => e.closest(s));
  const shown = (e) => {
    if (!e.isConnected || e.closest("[hidden], [inert], [aria-hidden=true]")) return false;
    const r = e.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) return false;
    const s = getComputedStyle(e);
    return s.visibility !== "hidden" && s.display !== "none" && Number(s.opacity) > 0;
  };
  const describe = (e) => {
    const id = e.id ? "#" + e.id : "";
    const cls = typeof e.className === "string" && e.className.trim() ? "." + e.className.trim().split(/\s+/).slice(0, 2).join(".") : "";
    const text = (e.getAttribute("aria-label") || e.textContent || e.getAttribute("placeholder") || "").trim().replace(/\s+/g, " ").slice(0, 40);
    return `<${e.tagName.toLowerCase()}${id}${cls}>${text ? " \"" + text + "\"" : ""}`;
  };
  const textOf = (e) => (e.textContent || "").trim();
  /** The accessible name, as browsers compute it for the cases the app uses. */
  const nameOf = (e) => {
    const by = e.getAttribute("aria-labelledby");
    if (by) {
      const t = by.split(/\s+/).map((id) => document.getElementById(id)).filter(Boolean).map(textOf).join(" ").trim();
      if (t) return t;
    }
    const label = e.getAttribute("aria-label");
    if (label && label.trim()) return label.trim();
    if (e.labels && e.labels.length) {
      const t = [...e.labels].map(textOf).join(" ").trim();
      if (t) return t;
    }
    if (e.tagName === "IMG" || (e.tagName === "INPUT" && e.type === "image")) return (e.getAttribute("alt") ?? "").trim() || null;
    if (e.tagName === "INPUT" && ["submit", "button", "reset"].includes(e.type)) return e.value || null;
    if (["BUTTON", "A", "SUMMARY", "OPTION"].includes(e.tagName) || /^(button|link|tab|menuitem|option|treeitem|checkbox|radio|switch)$/.test(e.getAttribute("role") || "")) {
      const own = [...e.querySelectorAll("img[alt], svg[aria-label], [aria-label]")].map((x) => x.getAttribute("alt") || x.getAttribute("aria-label")).join(" ");
      const t = (textOf(e) + " " + own).trim();
      if (t) return t;
    }
    const title = e.getAttribute("title");
    return title && title.trim() ? title.trim() : null;
  };

  if (!document.documentElement.lang) problems.push("3.1.1: the page names no language (<html lang>)");

  // Names.
  const named = "img, button, a[href], input:not([type=hidden]), select, textarea, summary, [role=button], [role=link], [role=tab], [role=checkbox], [role=radio], [role=switch], [role=slider], [role=combobox], [role=listbox], [role=menuitem], [role=treeitem], [role=dialog], iframe";
  for (const e of document.querySelectorAll(named)) {
    if (skipped(e) || !shown(e)) continue;
    if (e.tagName === "IMG" && e.getAttribute("alt") === "") continue; // decoration
    if (e.tagName === "IFRAME") {
      if (!e.getAttribute("title")?.trim()) problems.push(`4.1.2: frame without a title: ${describe(e)}`);
      continue;
    }
    if (!nameOf(e)) {
      const placeholder = e.getAttribute("placeholder");
      problems.push(placeholder
        ? `1.3.1: field named by its placeholder alone: ${describe(e)}`
        : `${e.tagName === "IMG" ? "1.1.1" : "4.1.2"}: no accessible name: ${describe(e)}`);
    }
  }
  // Ids the labels and ARIA point at.
  const ids = new Map();
  for (const e of document.querySelectorAll("[id]")) ids.set(e.id, (ids.get(e.id) || 0) + 1);
  for (const [id, n] of ids) if (n > 1 && !skip.some((s) => document.getElementById(id)?.closest(s))) problems.push(`4.1.1: id "${id}" is used ${n} times`);

  // Contrast.
  const rgba = (c) => {
    const m = c.match(/rgba?\(([^)]+)\)/);
    if (!m) return null;
    const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
    return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
  };
  const lum = ([r, g, b]) => {
    const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  };
  const over = (top, under) => {
    const a = top[3];
    return [0, 1, 2].map((i) => top[i] * a + under[i] * (1 - a)).concat(1);
  };
  /** What is behind `e`: its own and its ancestors' backgrounds, blended; null over an image. */
  const background = (e) => {
    const layers = [];
    for (let x = e; x; x = x.parentElement) {
      const s = getComputedStyle(x);
      if (s.backgroundImage && s.backgroundImage !== "none") return null;
      const c = rgba(s.backgroundColor);
      if (c && c[3] > 0) { layers.push(c); if (c[3] >= 1) break; }
    }
    let base = [255, 255, 255, 1];
    for (let i = layers.length - 1; i >= 0; i--) base = over(layers[i], base);
    return base;
  };
  const seen = new Set();
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (!n.textContent.trim()) continue;
    const e = n.parentElement;
    if (!e || seen.has(e) || skipped(e) || !shown(e) || e.closest("script, style, noscript, option, canvas")) continue;
    seen.add(e);
    // Disabled controls are exempt.
    if (e.closest("button:disabled, input:disabled, select:disabled, [aria-disabled=true]")) continue;
    const s = getComputedStyle(e);
    const fg = rgba(s.color);
    const bg = background(e);
    if (!fg || !bg) continue;
    const ratio = (a, b) => { const [l1, l2] = [lum(a), lum(b)].sort((x, y) => y - x); return (l1 + 0.05) / (l2 + 0.05); };
    const c = ratio(over(fg, bg), bg);
    const size = parseFloat(s.fontSize);
    const large = size >= 24 || (size >= 18.66 && Number(s.fontWeight) >= 700);
    const need = large ? 3 : 4.5;
    if (c < need - 0.01) problems.push(`1.4.3: contrast ${c.toFixed(2)}:1 (needs ${need}:1): ${describe(e)} ${s.color} on rgb(${bg.slice(0, 3).map(Math.round).join(", ")})`);
  }
  if (focus) {
    // The controls the keyboard reaches, for the focus check that follows.
    const focusable = [...document.querySelectorAll("a[href], button, input:not([type=hidden]), select, textarea, summary, [tabindex]:not([tabindex='-1'])")]
      .filter((e) => !skipped(e) && shown(e) && !e.disabled);
    focusable.forEach((e, i) => e.setAttribute("data-a11y-focus", String(i)));
    return { problems, focusable: focusable.length };
  }
  return { problems, focusable: 0 };
}

/** Whether the element numbered `i` shows its focus: an outline, or a box shadow, border,
 *  background, stroke, filter or underline that differs from the unfocused look. */
function focusShows(i) {
  const e = document.querySelector(`[data-a11y-focus="${i}"]`);
  if (!e) return null;
  // The control, the box around it (a search box that shows the focus of the field inside it,
  // `:focus-within`) and the shapes it draws with (an SVG node).
  const parts = [e, e.parentElement, e.parentElement?.parentElement, ...e.querySelectorAll("circle, rect, path")].filter(Boolean).slice(0, 6);
  const look = () => parts.map((x) => { const s = getComputedStyle(x); return [s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0 ? s.outlineColor + s.outlineWidth : "", s.boxShadow, s.borderColor, s.backgroundColor, s.stroke, s.strokeWidth, s.filter, s.textDecorationLine].join("|"); }).join("/");
  e.blur();
  const before = look();
  e.focus({ focusVisible: true });
  if (document.activeElement !== e) return { ok: true }; // not focusable after all
  const after = look();
  const s = getComputedStyle(e);
  const ok = (s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0) || after !== before;
  e.blur();
  const id = e.id ? "#" + e.id : "";
  return { ok, what: `<${e.tagName.toLowerCase()}${id}> "${(e.getAttribute("aria-label") || e.textContent || e.getAttribute("title") || "").trim().slice(0, 30)}"` };
}

/** The problems on the page, one line each. Focus is checked with the keyboard's look
 *  (`:focus-visible`), after a key press. */
export async function check(page, { skip = [], focus = true } = {}) {
  const { problems, focusable } = await page.evaluate(inPage, { skip, focus });
  if (focus && focusable) {
    await (page.keyboard ?? page.page().keyboard).press("Shift");
    for (let i = 0; i < focusable; i++) {
      const r = await page.evaluate(focusShows, i);
      if (r && !r.ok) problems.push(`2.4.7: no visible focus: ${r.what}`);
    }
    await page.evaluate(() => { for (const e of document.querySelectorAll("[data-a11y-focus]")) e.removeAttribute("data-a11y-focus"); });
  }
  return problems;
}
