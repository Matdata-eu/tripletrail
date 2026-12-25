// Sign-in for the tools app (#44). The tools read anonymously where the server allows it;
// otherwise, or to read more, "Sign in with a key" asks for an API key. With browser sign-in
// (single sign-on, enterprise#15), the browser signs in with the provider instead and holds a
// session cookie. The key is kept for
// this tab only (sessionStorage), never beside the admin UI's token, and sent only with this
// server's own requests, as `Authorization: Bearer`. The tools have no admin token prompt and
// no "view as". Every request says `X-TripleTrail-Client: tools`: a hint for the logs, not proof.
// An ES module, which the shell loads.

const KEY = "tripletrail-tools-key";
const CLIENT = "tools";

let off = false;
/** Turns sign-in off for this page (an embedded view, #47): no key is read or sent, and no
 *  dialog opens. */
function disable() {
  off = true;
}
/** The key signed in with, or null. */
function key() {
  if (off) return null;
  try { return sessionStorage.getItem(KEY) || null; } catch (e) { return null; }
}
function keep(k) {
  try { if (k) sessionStorage.setItem(KEY, k); else sessionStorage.removeItem(KEY); } catch (e) { /* storage off */ }
}
/** The headers of a request to this server: the client hint, and the key once signed in. */
function headers() {
  const h = { "X-TripleTrail-Client": CLIENT };
  const k = key();
  if (k) h.Authorization = "Bearer " + k;
  return h;
}
/** Whether `url` goes to this server, the only one the key is sent to. */
function ours(url) {
  try {
    const origin = new URL(url, location.href).origin;
    // A static bundle of the tools (#47) reads from a server elsewhere: the key goes there.
    return origin === location.origin || origin === window.ttServerOrigin?.();
  } catch (e) { return false; }
}

/** The address of a browser sign-in (single sign-on, enterprise#15) that comes back to `back`. */
function loginUrl(login, back) {
  const url = login + (login.includes("?") ? "&" : "?") + "return=" + encodeURIComponent(back);
  return window.ttUrl?.(url) ?? url;
}
const AWAY = "tripletrail-tools-sso-away";
/**
 * Goes through the browser sign-in and back to `back`, unless it was tried from here a moment
 * ago (a sign-in that does not let this browser read would go round forever): then false, and
 * the caller asks instead.
 */
function away(back, login) {
  if (off) return false;
  if (ending) return true;
  let last = null;
  try { last = JSON.parse(sessionStorage.getItem(AWAY) || "null"); } catch (e) { /* storage off */ }
  if (last && last.back === back && Date.now() - last.at < 60000) return false;
  try { sessionStorage.setItem(AWAY, JSON.stringify({ back, at: Date.now() })); } catch (e) { /* storage off */ }
  location.assign(loginUrl(login, back));
  return true;
}
const LEFT = "tripletrail-tools-sso-left";
let left = null;
/** Whether the sign-out that led to this page went by the provider too. The mark is for that one
 *  visit: a session that ends by itself later, in the same tab, did not. */
function leftProvider() {
  if (left === null) {
    try { left = !!sessionStorage.getItem(LEFT); sessionStorage.removeItem(LEFT); } catch (e) { left = false; }
  }
  return left;
}
/** Set once the session is being ended (#1905): the page's requests still under way then answer
 *  401, which must neither sign in again, before the page has left, nor ask for a key. */
let ending = false;
/** Ends this browser's single sign-on session, then loads the page again, or goes to `then`
 *  (the signed-out page, when the page would sign in again at once: enterprise#200). When the
 *  server names an address to sign out at the provider too (enterprise#202), the browser goes
 *  there first, and the provider sends it back to the same page. */
async function endSession(logout, then) {
  ending = true;
  let at = null;
  try {
    const back = then || location.pathname + location.search + location.hash;
    const r = await fetch(logout + "?return=" + encodeURIComponent(back), { method: "POST" });
    if (r.status === 200) at = (await r.json()).signOutAtProvider;
  } catch (e) { /* signed out or not, the page loads again */ }
  try { if (at && then) sessionStorage.setItem(LEFT, "1"); else sessionStorage.removeItem(LEFT); } catch (e) { /* storage off */ }
  if (at) location.replace(at); else if (then) location.replace(then); else location.reload();
}

let open = null;
/**
 * Opens the "Sign in with a key" dialog (once: a second ask while it is open only updates its
 * message). `check(key)` asks the server with the key and throws an error with `status` when
 * it is refused. Signed in, the page loads again at the same address, so every tool asks again
 * with the key.
 */
function dialog({ el, check, message, sso = [] }) {
  if (off || ending) return null;
  if (open) {
    if (message) open.querySelector(".sign-in-why").textContent = message;
    return open;
  }
  const input = el("input", { type: "password", name: "key", id: "sign-in-key", autocomplete: "off", spellcheck: "false", required: true });
  const status = el("p", { class: "sign-in-status small", role: "status", "aria-live": "polite" });
  const submit = el("button", { class: "btn primary", type: "submit" }, "Sign in");
  const d = el("dialog", { class: "dlg sign-in", id: "sign-in", "aria-labelledby": "sign-in-title" },
    el("form", { method: "dialog", onsubmit: async (e) => {
      e.preventDefault();
      const k = input.value.trim();
      if (!k) return;
      submit.disabled = true;
      status.className = "sign-in-status small";
      status.textContent = "Checking the key…";
      try {
        await check(k);
        keep(k);
        status.textContent = "Signed in.";
        location.reload();
      } catch (err) {
        status.className = "sign-in-status small error";
        status.textContent = err.status === 401 ? "This server does not know that key, or it has expired."
          : err.status === 429 ? "Too many unknown keys from here: try again later." : (err.message || String(err));
        submit.disabled = false;
        input.select();
      }
    } },
    el("div", { class: "dlg-head" }, el("h2", { id: "sign-in-title" }, "Sign in with a key"),
      el("button", { class: "icon-btn close", type: "button", "aria-label": "Close", onclick: () => d.close() }, "✕")),
    el("div", { class: "dlg-body" },
      el("p", { class: "sign-in-why" }, message || "Sign in to read what your key may read."),
      // The server's browser sign-ins (single sign-on, enterprise#15): back here afterwards.
      ...(sso.length ? [el("div", { class: "toolbar sign-in-sso" }, ...sso.map((c) => el("a", { class: "btn primary", href: c.href }, "Sign in with " + c.name))),
        el("p", { class: "muted small" }, "Or sign in with an API key:")] : []),
      el("label", { class: "field", for: "sign-in-key" }, "API key", input),
      el("p", { class: "muted small" }, "The key is kept in this tab only, until you sign out or close it, and sent only to this server."),
      status,
      el("div", { class: "toolbar" }, submit, el("button", { class: "btn", type: "button", onclick: () => d.close() }, "Cancel")))));
  d.addEventListener("close", () => { d.remove(); open = null; document.getElementById("tools-sign-in")?.focus(); });
  document.body.append(d);
  open = d;
  d.showModal();
  input.focus();
  return d;
}
/** Signs out: forgets the key and loads the page again, anonymous. */
function signOut() {
  keep(null);
  location.reload();
}

export { key, headers, ours, dialog, signOut, disable, loginUrl, away, endSession, leftProvider, KEY };
