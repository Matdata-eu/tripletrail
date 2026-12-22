- Add-only access: the policy terms `sg:appendAllGraphs` and `sg:appendGraph` let a caller add
  triples to the dataset or a graph but never remove or replace any. SPARQL updates that may
  delete (`DELETE`, `CLEAR`, `DROP`, `COPY`, `MOVE`), Graph Store `PUT`/`DELETE` and REST
  writes that remove or replace a value are refused as a whole. Adding grants no reading, so
  give `sg:readAllGraphs` or `sg:readGraph` as well to a caller that must read. The Access
  page offers "add only" and "read, add only" per graph (#1520).
