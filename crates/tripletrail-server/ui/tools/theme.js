// The stored theme, applied before anything paints (same key and values as MatGUI and the
// admin UI). A classic script the tools app's page loads in its head: the page's policy runs no
// inline script (#1335).
(function () {
  var pref = document.documentElement.getAttribute("data-ui-theme") || "auto";
  try { pref = localStorage.getItem("tripletrail-theme") || pref; } catch (e) {}
  var dark = pref === "dark" || (pref === "auto" && window.matchMedia && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.setAttribute("data-theme", dark ? "dark" : "light");
})();
