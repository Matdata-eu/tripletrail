- `COPY SILENT` and `MOVE SILENT` of a graph that does not exist leave their target as it is, as on
  Fuseki. They emptied it. Without `SILENT`, `COPY` and `ADD` of such a graph answer 400 and
  change nothing, as `MOVE` did.
