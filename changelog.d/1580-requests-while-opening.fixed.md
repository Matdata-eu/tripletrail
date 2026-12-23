- While a server opens its datasets after a start, a request for one that isn't open yet, or for
  an alias of it, answers `503` with `Retry-After` instead of `404`, so a client can tell "not
  yet" from "no such dataset". The paths without a dataset name (`/query`, `/update`) no longer
  go to the first of several datasets that opens (#1580).
