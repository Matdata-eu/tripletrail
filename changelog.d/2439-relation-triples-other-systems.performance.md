- A relation triple between two classes (`?building geo:sfIntersects ?zone`) takes about as long as
  the join written with a `FILTER` (#2439). Before, a class outside the query in another coordinate
  system made it up to a hundred times slower. A spatial test between two sides that another value
  joins, such as an equal `ex:nr`, now compares only those rows.
