- Every write of a dataset's shapes is recorded as a PROV-O activity: who made it, when, its
  note, the version it made from which, and each shape and field that changed, with old and new
  values. The records are kept in the shapes folder's `history/` and `…/shapes/sparql` reads
  them as the graph `urn:tripletrail:shapes:history` (#1347).
