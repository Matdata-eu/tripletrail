// A small Markdown renderer for the user guide and the reference pages, on Node's standard library.
// It covers what those pages use: headings (with GitHub's anchor names), paragraphs, fenced code,
// nested lists, tables, block quotes, rules, and inline code, links, autolinks, bold and italic.
// Raw HTML is shown as text, never passed through, except an empty `<a id="…"></a>`, a place to link
// to. A comment is left out, and the guide's `<!-- test: … -->` comments label the code block that follows them.
//
//   render(markdown, { link(href) -> href }) -> { html, title, headings: [{ level, id, text }] }

const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

// GitHub's anchor for a heading: lower case, punctuation dropped, spaces to dashes; repeats get -1, -2.
export function slugger() {
  const seen = new Map();
  return (text) => {
    const base = text.toLowerCase().trim().replace(/[^\p{L}\p{N}\p{M} _-]/gu, "").replace(/ /g, "-");
    const n = seen.get(base);
    seen.set(base, n === undefined ? 0 : n + 1);
    return n === undefined ? base : `${base}-${n + 1}`;
  };
}

// The text of inline Markdown, as GitHub reads it for an anchor or a title.
export function plain(s) {
  return s
    .replace(/`+([^`]*?)`+/g, "$1")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\\([\\`*_{}[\]()#+\-.!|<>])/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(^|\W)[*_](\S.*?\S|\S)[*_](?=\W|$)/g, "$1$2");
}

export function inline(src, link = (h) => h) {
  const keep = [];
  const hold = (html) => `\u0000${keep.push(html) - 1}\u0000`;
  let s = src
    // Code spans first: nothing inside them is Markdown.
    .replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, (_, _t, code) => hold(`<code>${esc(code.replace(/^ (.*) $/, "$1"))}</code>`))
    .replace(/<(https?:\/\/[^\s>]+)>/g, (_, url) => hold(`<a href="${esc(link(url))}">${esc(url)}</a>`))
    .replace(/<!--[\s\S]*?-->/g, () => hold(""))
    .replace(/<a id="([\w-]+)"><\/a>/g, (_, id) => hold(`<a id="${id}"></a>`))
    .replace(/\\([\\`*_{}[\]()#+\-.!|<>~])/g, (_, c) => hold(esc(c)));
  s = esc(s);
  // Links: the text may hold code spans (already held) and emphasis.
  s = s.replace(/!?\[([^\[\]]*)\]\(([^()\s]+(?:\([^()\s]*\))?[^()\s]*)(?:\s+&quot;[^&]*&quot;)?\)/g, (_, text, href) =>
    hold(`<a href="${esc(link(href.replace(/&amp;/g, "&")))}">${emphasis(text)}</a>`));
  s = emphasis(s);
  // Bare URLs in prose, as GitHub links them.
  s = s.replace(/(^|[\s(])(https?:\/\/[^\s<]*[^\s<.,:;)'"!?])/g, (_, pre, url) => `${pre}<a href="${url}">${url}</a>`);
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => keep[i]).replace(/\u0000(\d+)\u0000/g, (_, i) => keep[i]);
}

function emphasis(s) {
  return s
    .replace(/\*\*(?=\S)([\s\S]*?\S)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|[^\w])__(?=\S)([\s\S]*?\S)__(?![\w])/g, "$1<strong>$2</strong>")
    .replace(/(^|[^\w*])\*(?=[^\s*])([^*]*?[^\s*])\*(?![\w*])/g, "$1<em>$2</em>")
    .replace(/(^|[^\w])_(?=[^\s_])([^_]*?[^\s_])_(?![\w])/g, "$1<em>$2</em>");
}

const FENCE = /^(\s*)(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/;
const LIST = /^( {0,3})([-*+]|\d{1,9}[.)])( +|$)/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const TABLE_SEP = /^\s*\|?\s*:?-{1,}:?\s*(\|\s*:?-{1,}:?\s*)*\|?\s*$/;
const COMMENT = /^\s*<!--([\s\S]*?)-->\s*$/;

// Starts a block other than a paragraph, so it ends the paragraph before it.
const interrupts = (line, next) =>
  FENCE.test(line) || HEADING.test(line) || RULE.test(line) || /^\s*>/.test(line) || COMMENT.test(line) ||
  /^ {0,3}([-*+]|1[.)]) +\S/.test(line) || (line.includes("|") && next !== undefined && TABLE_SEP.test(next) && next.includes("-"));

const splitRow = (line) => {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells = [];
  let cell = "", code = 0;
  for (let i = 0; i < row.length; i++) {
    const c = row[i];
    if (c === "\\" && row[i + 1] === "|") { cell += code ? "|" : "\\|"; i++; continue; }
    if (c === "`") code ^= 1;
    if (c === "|" && !code) { cells.push(cell.trim()); cell = ""; continue; }
    cell += c;
  }
  cells.push(cell.trim());
  return cells;
};

export function render(markdown, { link = (h) => h } = {}) {
  const slug = slugger();
  const headings = [];
  let title = null;
  const lines = markdown.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n");
  const html = blocks(lines, true);
  return { html, title, headings };

  function blocks(lines, top, tight = false) {
    const out = [];
    let note = null; // the guide's test comment for the next code block
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      if (!line.trim()) { i++; continue; }

      let m;
      if ((m = line.match(COMMENT)) || /^\s*<!--/.test(line)) {
        let text = line;
        while (!text.includes("-->") && i + 1 < lines.length) text += "\n" + lines[++i];
        const t = text.match(/<!--\s*test:\s*([\s\S]*?)\s*-->/);
        note = t ? t[1] : null;
        i++;
        continue;
      }
      if ((m = line.match(FENCE))) {
        const [, indent, fence, lang] = m;
        const body = [];
        i++;
        while (i < lines.length && !new RegExp(`^\\s*${fence[0] === "`" ? "`" : "~"}{${fence.length},}\\s*$`).test(lines[i])) {
          body.push(lines[i].startsWith(indent) ? lines[i].slice(indent.length) : lines[i].trimStart());
          i++;
        }
        i++;
        out.push(code(body.join("\n"), lang, note));
        note = null;
        continue;
      }
      note = null;
      if ((m = line.match(HEADING))) {
        const level = m[1].length, text = m[2];
        const id = slug(plain(text));
        if (level === 1 && title === null && top) title = plain(text);
        else headings.push({ level, id, text: plain(text) });
        out.push(`<h${level} id="${esc(id)}">${inline(text, link)}<a class="anchor" href="#${esc(id)}" aria-label="Link to this section">#</a></h${level}>`);
        i++;
        continue;
      }
      if (RULE.test(line)) { out.push("<hr>"); i++; continue; }
      if (/^\s*>/.test(line)) {
        const quote = [];
        while (i < lines.length && lines[i].trim() && /^\s*>/.test(lines[i])) quote.push(lines[i++].replace(/^\s*> ?/, ""));
        out.push(`<blockquote>${blocks(quote, false)}</blockquote>`);
        continue;
      }
      if (line.includes("|") && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1]) && lines[i + 1].includes("-")) {
        const head = splitRow(line);
        const align = splitRow(lines[i + 1]).map((c) => (c.endsWith(":") ? (c.startsWith(":") ? "center" : "right") : ""));
        const rows = [];
        i += 2;
        while (i < lines.length && lines[i].trim() && lines[i].includes("|")) rows.push(splitRow(lines[i++]));
        const cell = (tag, text, k) => `<${tag}${align[k] ? ` style="text-align:${align[k]}"` : ""}>${inline(text, link)}</${tag}>`;
        out.push(`<div class="table-wrap"><table><thead><tr>${head.map((c, k) => cell("th", c, k)).join("")}</tr></thead><tbody>${
          rows.map((r) => `<tr>${head.map((_, k) => cell("td", r[k] ?? "", k)).join("")}</tr>`).join("")}</tbody></table></div>`);
        continue;
      }
      if ((m = line.match(LIST))) {
        const ordered = /\d/.test(m[2]);
        const start = ordered ? parseInt(m[2], 10) : 1;
        const items = [];
        let loose = false;
        while (i < lines.length) {
          const im = lines[i].match(LIST);
          if (!im || /\d/.test(im[2]) !== ordered) break;
          const width = im[1].length + im[2].length + Math.min(im[3].length || 1, 4);
          const item = [lines[i].slice(width)];
          i++;
          while (i < lines.length) {
            const l = lines[i];
            if (!l.trim()) {
              // A blank line ends the item unless the next line is indented into it.
              let j = i;
              while (j < lines.length && !lines[j].trim()) j++;
              if (j < lines.length && lines[j].search(/\S/) >= width) { item.push(...lines.slice(i, j)); i = j; loose = loose || !FENCE.test(lines[j]); continue; }
              break;
            }
            if (l.search(/\S/) >= width) { item.push(l.slice(width)); i++; continue; }
            // A line that is not indented continues the item's paragraph, unless it starts a block.
            if (!LIST.test(l) && !interrupts(l, lines[i + 1]) && item[item.length - 1].trim()) { item.push(l.trim()); i++; continue; }
            break;
          }
          items.push(item);
          if (i < lines.length && !lines[i].trim()) {
            let j = i;
            while (j < lines.length && !lines[j].trim()) j++;
            const next = lines[j] && lines[j].match(LIST);
            if (next && /\d/.test(next[2]) === ordered && next[1].length === m[1].length) { i = j; loose = true; continue; }
          }
        }
        const lis = items.map((item) => {
          return `<li>${blocks(item, false, !loose)}</li>`;
        });
        out.push(ordered ? `<ol${start !== 1 ? ` start="${start}"` : ""}>${lis.join("")}</ol>` : `<ul>${lis.join("")}</ul>`);
        continue;
      }
      const para = [line.trim()];
      i++;
      while (i < lines.length && lines[i].trim() && !interrupts(lines[i], lines[i + 1])) para.push(lines[i++].trim());
      const text = inline(para.join("\n"), link).replace(/ {2,}\n/g, "<br>\n");
      out.push(tight ? text : `<p>${text}</p>`);
    }
    return out.join("\n");
  }
}

// A code block, labelled from the guide's test comment: a file it writes, its output, or a command.
function code(text, lang, note) {
  let label = lang || "", kind = "";
  if (note) {
    const enterprise = /^enterprise\s+/.test(note);
    const n = note.replace(/^(enterprise|open)\s+/, "");
    if (/^file\s+/.test(n)) label = n.replace(/^file\s+/, "");
    else if (/^output/.test(n)) { label = "output"; kind = " output"; }
    if (enterprise) kind += " enterprise";
  }
  const bar = label || kind.includes("enterprise")
    ? `<div class="code-bar"><span>${esc(label)}</span>${kind.includes("enterprise") ? '<span class="badge">Enterprise</span>' : ""}</div>`
    : "";
  return `<div class="code${kind}">${bar}<pre><code${lang ? ` class="language-${esc(lang)}"` : ""}>${esc(text)}</code></pre></div>`;
}
