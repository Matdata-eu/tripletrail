- The tools app is checked against WCAG 2.1 AA in both themes (#46: names, labels, contrast,
  visible focus, language): muted text and the dark theme's filled buttons have
  enough contrast, a selected Explore node shows its focus, the Explore graph is a group of
  buttons for screen readers with "The graph as a list" beside it, and the Map has "Features
  in view", a list of what is drawn that opens each feature. `serve` now serves the tools app
  at `/~/` beside the admin UI by default (`--ui admin,tools`); `--ui admin` keeps the admin
  UI alone, and the describe pages' Map and Explore buttons then open the admin UI's.
