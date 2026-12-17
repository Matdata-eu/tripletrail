- Under `--base-path`, the web UI no longer puts the path in front of `/cdn-cgi/` (#588): a
  CDN such as Cloudflare answers that path at the root of the site, and its Web Analytics
  beacon posted to `/tt/cdn-cgi/rum`, which answered `404` and lost the page view. See
  [the server](docs/server.md#under-a-path---base-path).
