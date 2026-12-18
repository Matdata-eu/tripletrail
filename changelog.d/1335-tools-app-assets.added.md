- The tools app asks for nothing under `/$/` (#1335). Its files are at
  `/~/assets/{version}-{digest}/`, kept for a year (`immutable`), and its page has an `ETag`. Its
  datasets come from `/~/config.json`. Its pages, files and config answer without credentials,
  and every page sends a full `Content-Security-Policy` (`default-src 'self'`, with the base
  maps' hosts), `nosniff` and `Referrer-Policy: same-origin`. With the tools app on, the
  describe pages load their scripts from there too.
