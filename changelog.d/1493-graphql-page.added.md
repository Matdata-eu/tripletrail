- A **GraphQL** tab in the admin UI (`/$/ui/graphql/{ds}`) and the tools app (`/~/{ds}/graphql`)
  replaces the stand-alone GraphQL playground (#1493). Its editor (CodeMirror with cm6-graphql,
  MIT) completes fields, arguments and types from the dataset's schema (Ctrl+Space), marks what
  the schema lacks before you run, and Ctrl+click opens a field in the schema pane. **Examples**
  are written from the schema and the dataset's first record, so each runs as it is, and
  **Prettify** lays a query out. A browser opening `/{ds}/graphql` is sent to the page (the tools
  app's when the server has no admin UI), and `--tools-config` takes `graphql` in a dataset's
  `tools`.
