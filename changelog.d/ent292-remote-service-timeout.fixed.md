- A `SERVICE` call to a remote endpoint, and a source read from a URL, ends with its query: at the
  query's timeout, or when its client leaves. Before, only `--service-timeout` ended a call.
  `SERVICE SILENT` does not hide the query's own timeout.
