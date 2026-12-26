// The Map page's refresh (#2070): a button that asks for everything the map shows again, an
// interval that does so by itself, and a line on the map that says when the data is from.
// map.js calls MapRefresh.control(ctx) once the map is made.
//
// A refresh asks the dataset's tile version first (`/{ds}/tiles/version`). At an interval,
// nothing more is asked while that is the version shown already; the button always asks for
// everything. The interval is in the page's link as `refresh=SECONDS`, so that a shared link or
// a wall screen keeps it, and it rests while the page is hidden.

/** The intervals offered, in seconds; 0 is off. */
const CHOICES = [0, 5, 30, 60];

/** The interval of a link's `refresh`, in seconds: one of CHOICES, else 0 (off). */
const readEvery = (value) => (CHOICES.includes(Number(value)) ? Number(value) : 0);

/** An interval as the menu shows it. */
const word = (every) => (!every ? "Off" : every < 60 ? `Every ${every} seconds` : every === 60 ? "Every minute" : `Every ${every / 60} minutes`);

/** What the line on the map says: everything is of the time `all`; the tiles may be of a later
 *  one, `tiles`, as the page moves them to new data by itself. */
function asOf({ all, tiles, every, failed }, clock) {
  let text = tiles && tiles > all ? `Map as of ${clock(tiles)}, counts of ${clock(all)}` : `Data as of ${clock(all)}`;
  if (failed) text += ", refresh failed";
  else if (every) text += ` · ${word(every).toLowerCase()}`;
  return text;
}

/** The refresh as map controls. `ctx`: {ui, icon(name), menu(options) (a button with a menu of
 *  choices), every (seconds, 0 for off), setEvery(seconds), version (the one shown, or null),
 *  askVersion() (the dataset's version now, null when it keeps none), reload() (everything the
 *  map shows, again; answers whether that is of the data as it is)}. `seen(version)` tells it of a version seen on the way. */
function control(ctx) {
  const { ui } = ctx;
  const el = (...a) => ui.el(...a);
  const clock = (d) => d.toLocaleTimeString();
  let every = ctx.every;
  let whole = ctx.version; // the version everything shown is of
  let all = new Date();
  let tiles = null;
  let failed = null;
  let running = false;
  let timer = null;

  const line = el("div", { class: "maplibregl-ctrl map-asof", id: "map-asof" });
  // Said to a screen reader for the button only: an interval would never stop talking.
  const said = el("span", { class: "visually-hidden", role: "status" });
  const say = () => {
    line.textContent = asOf({ all, tiles, every, failed }, clock);
    line.classList.toggle("bad", !!failed);
    if (failed) line.title = failed.message || String(failed); else line.removeAttribute("title");
  };
  const button = el("button", { type: "button", class: "map-ctrl-btn", id: "map-refresh", title: "Refresh the map", "aria-label": "Refresh the map",
    onclick: () => run(true) }, ctx.icon("refresh"));

  async function run(asked) {
    if (running) return;
    running = true;
    const at = new Date();
    if (asked) { button.classList.add("busy"); said.textContent = ""; }
    try {
      const now = await ctx.askVersion();
      if (asked || !now || now !== whole) {
        // Not all of the data as it is yet: the time stays, and the next turn asks again.
        if (await ctx.reload(asked)) { whole = now; all = at; }
      } else all = at;
      failed = null;
    } catch (e) { failed = e; }
    running = false;
    button.classList.remove("busy");
    say();
    if (asked) said.textContent = line.textContent;
  }

  const tick = () => { if (document.visibilityState === "visible") run(false); };
  const back = () => { if (every) tick(); };
  function start() {
    clearInterval(timer);
    timer = every ? setInterval(tick, every * 1000) : null;
    menu.button.classList.toggle("on", every > 0);
  }
  const menu = ctx.menu({ name: "Refresh by itself", icon: "clock", id: "map-refresh-every",
    choices: CHOICES.map((c) => ({ key: c, title: word(c) })), current: () => every,
    pick: (c) => { every = c; ctx.setEvery(c); start(); say(); tick(); } });

  const box = el("div", { class: "maplibregl-ctrl maplibregl-ctrl-group map-ctrl" }, button, menu.wrap, said);
  const stop = () => { clearInterval(timer); document.removeEventListener("visibilitychange", back); };
  document.addEventListener("visibilitychange", back);
  start();
  say();
  return {
    control: { onAdd: () => box, onRemove: () => { stop(); menu.remove(); box.remove(); } },
    line: { onAdd: () => line, onRemove: () => line.remove() },
    seen(version) {
      if (version === whole) all = new Date(); else tiles = new Date();
      say();
    },
  };
}

export { control, readEvery, word, asOf, CHOICES };
