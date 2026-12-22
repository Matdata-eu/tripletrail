- An **API** tab in the admin UI (`/$/ui/api/{ds}`) and the tools app (`/~/{ds}/api`) shows the
  dataset's REST API in Swagger UI, with the other tools' dataset picker (#1489). **Try it out**
  sends the page's own credentials (the admin token and **View as**, or the tools app's key and
  shapes profile), and Swagger UI follows the dark theme. It replaces the stand-alone docs page
  at the same admin address; `/{ds}/api/v1` names it as `docs`, the tools app's page when the
  server has no admin UI. `--tools-config` takes `api` in a dataset's `tools`.
