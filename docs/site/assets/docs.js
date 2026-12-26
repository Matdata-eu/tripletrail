// The documentation site's behaviour: light and dark, search, the chapter list on phones, copy
// buttons on code, the version menu and the current section in "On this page".
(function () {
  const root = document.currentScript.dataset.root || "";

  // Light and dark: the choice is kept under the name that the server's web UI uses, which shares
  // it when the server itself serves these pages (--docs-dir).
  const html = document.documentElement;
  document.querySelectorAll("[data-theme-toggle]").forEach((toggle) => toggle.addEventListener("click", () => {
    const next = getComputedStyle(html).colorScheme.includes("dark") ? "light" : "dark";
    html.dataset.theme = next;
    try { localStorage.setItem("tripletrail-theme", next); } catch (e) { /* kept for this page only */ }
  }));

  // Search: search.js holds each section's page, heading, address and the start of its text.
  const box = document.querySelector(".search input"), list = document.querySelector(".search-results");
  let index = null, hits = [], pick = -1;
  const load = () => index || (index = new Promise((found, failed) => {
    const script = document.createElement("script");
    script.src = root + "search.js";
    script.onload = () => found(window.docsSearch);
    script.onerror = () => { index = null; failed(new Error("no search index")); };
    document.head.append(script);
  }));
  const show = () => {
    list.hidden = false;
    list.innerHTML = hits.length ? "" : '<li class="none">Nothing found</li>';
    hits.forEach((h, k) => {
      const li = document.createElement("li"), a = document.createElement("a");
      a.href = root + h.u;
      if (k === pick) a.setAttribute("aria-selected", "true");
      const b = document.createElement("b"); b.textContent = h.h ? `${h.h} · ${h.p}` : h.p;
      const s = document.createElement("small"); s.textContent = h.t.slice(0, 140);
      a.append(b, s); li.append(a); list.append(li);
    });
  };
  box.addEventListener("focus", load);
  box.addEventListener("input", async () => {
    const words = box.value.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) { list.hidden = true; return; }
    const all = await load();
    hits = all.map((e) => {
      const head = (e.h + " " + e.p).toLowerCase(), text = e.t.toLowerCase();
      let score = 0;
      for (const w of words) {
        if (head.includes(w)) score += 3; else if (text.includes(w)) score += 1; else return null;
      }
      return [score, e];
    }).filter(Boolean).sort((a, b) => b[0] - a[0]).slice(0, 12).map((x) => x[1]);
    pick = -1;
    show();
  });
  box.addEventListener("keydown", (e) => {
    if (list.hidden) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); pick = Math.max(-1, Math.min(hits.length - 1, pick + (e.key === "ArrowDown" ? 1 : -1))); show(); }
    else if (e.key === "Enter" && hits[Math.max(pick, 0)]) location.href = root + hits[Math.max(pick, 0)].u;
    else if (e.key === "Escape") { list.hidden = true; box.blur(); }
  });
  document.addEventListener("click", (e) => { if (!e.target.closest(".search")) list.hidden = true; });
  addEventListener("keydown", (e) => {
    if (e.key === "/" && !/input|textarea|select/i.test(document.activeElement.tagName)) { e.preventDefault(); box.focus(); }
  });

  // The chapter list on phones.
  const btn = document.querySelector(".nav-btn"), nav = document.getElementById("docs-nav");
  btn && btn.addEventListener("click", () => btn.setAttribute("aria-expanded", nav.classList.toggle("open")));

  // Version menu: its values are paths from the root of the site.
  const version = document.querySelector("[data-version]");
  version && version.addEventListener("change", () => { location.href = root + version.value + location.hash; });

  // Copy buttons.
  document.querySelectorAll(".doc .code").forEach((block) => {
    let bar = block.querySelector(".code-bar");
    if (!bar) { bar = document.createElement("div"); bar.className = "code-bar"; bar.append(document.createElement("span")); block.prepend(bar); }
    const copy = document.createElement("button");
    copy.type = "button"; copy.className = "copy"; copy.textContent = "Copy";
    copy.addEventListener("click", () => navigator.clipboard.writeText(block.querySelector("pre").innerText).then(() => {
      copy.textContent = "Copied"; setTimeout(() => (copy.textContent = "Copy"), 1500);
    }));
    bar.append(copy);
  });

  // Mark the section being read in "On this page".
  const links = [...document.querySelectorAll(".docs-toc a")];
  if (links.length && "IntersectionObserver" in window) {
    const byId = new Map(links.map((a) => [decodeURIComponent(a.hash.slice(1)), a]));
    const seen = new Set();
    const io = new IntersectionObserver((entries) => {
      entries.forEach((e) => (e.isIntersecting ? seen.add(e.target.id) : seen.delete(e.target.id)));
      const first = [...byId.keys()].find((id) => seen.has(id));
      if (first) links.forEach((a) => a.classList.toggle("here", a === byId.get(first)));
    }, { rootMargin: "-70px 0px -60% 0px" });
    byId.forEach((_, id) => { const h = document.getElementById(id); h && io.observe(h); });
  }
})();
