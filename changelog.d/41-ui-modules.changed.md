- The web UI's scripts are split into core, tools and admin modules (#41). The form renderer
  moved from the classic script `/$/ui/forms.js` (now 404) to the ES module
  `/$/ui/core/forms.js`: import it (`import * as Forms from "/$/ui/core/forms.js"`), or, on the
  admin pages, read `window.TripleTrailForms` as before. The other moved scripts were internal.
