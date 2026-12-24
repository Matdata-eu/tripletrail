- The CSV that the Map page's **Overview** downloads gives each feature's IRI as `id`. Before, it
  had the id of the OGC API, with `#`, `?` and `%` percent-encoded, and with `--base-iri` only the
  local part (#1635).
