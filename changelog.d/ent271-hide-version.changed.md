- `--hide-version` leaves the version out of everything a caller without credentials gets, not only
  the `Server` header: the web UI's pages, settings and release notes, `/$/server`, `/$/metrics`,
  the OGC API's definition and the MCP endpoint. Whoever signs in, or gives a key or the admin
  token, sees it as before.
