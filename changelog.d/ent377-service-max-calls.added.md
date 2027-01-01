- `--service-max-calls` limits how many `SERVICE` calls to other endpoints run at once, over all
  datasets: a quarter of `--threads` by default. Past it a query gets a 503 that says so.
