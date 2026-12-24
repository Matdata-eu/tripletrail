- A distance bound with `BIND` and tested in the `FILTER` of a join came back empty in every
  row when one side of the join was a sub-select and most of its resources had several matches.
  An `ORDER BY` or `MIN` of that distance was then wrong too, and a second test of it could leave
  out every row (#1690).
