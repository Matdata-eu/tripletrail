- `/{ds}/search/results` takes `ids` in its model: only those resources (at most 1,000). It and
  `search/sparql` also take their parameters as a form in a `POST`, for models too long for an
  address (#1494).
