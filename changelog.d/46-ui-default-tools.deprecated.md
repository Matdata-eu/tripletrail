- `serve --ui`'s default `admin` is deprecated (#46): from 0.6.0, `serve` also serves the
  tools app at `/~/` (search, the map, Explore, describe and query for the people who read the
  data) beside the admin UI, as `--ui admin,tools`, and the describe pages' Map and Explore
  buttons open it. Give `--ui admin` (or `TRIPLETRAIL_UI=admin`) to keep today's behaviour.
