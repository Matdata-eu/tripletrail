- A value that only the dataset's kept RDFS or OWL entailment infers can no longer be edited by
  accident, which left the record with two values. The Records form shows it as derived, with the
  key it follows from, and the REST API (single writes, batches and CSV import) refuses to
  change or remove it with a 422 that names that key. New values are never written into the
  inferred graph, and `?dry=true` lists the `inferred` values (#1774).
