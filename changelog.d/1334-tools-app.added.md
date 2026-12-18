- The tools app at `/~/` (#1334): search, the map, Explore, describe pages and queries for the
  people who read the data, without the admin pages, with a start page that finds a resource by
  name. `serve --ui admin|tools|admin,tools|none` chooses the web UIs (`admin,tools` by default, #46);
  `--no-ui` is `--ui none`. With the tools only, `/` opens the tools app and the admin UI
  answers 404.
