// Sign-in for the tools app (#44). The tools read anonymously where the server allows it;
// otherwise, or to read more, "Sign in with a key" asks for an API key. The key is kept for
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

let open = null;
/**
 * Opens the "Sign in with a key" dialog (once: a second ask while it is open only updates its
 * message). `check(key)` asks the server with the key and throws an error with `status` when
 * it is refused. Signed in, the page loads again at the same address, so every tool asks again
 * with the key.
 */
function dialog({ el, check, message }) {
  if (off) return null;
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

export { key, headers, ours, dialog, signOut, disable, KEY };
