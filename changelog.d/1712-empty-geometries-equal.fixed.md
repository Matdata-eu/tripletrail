- A join on `geof:sfEquals`, `st:ST_Equals` or `geo:sfEquals` between two variables returns the
  pairs in which both geometries are empty (`POINT EMPTY`), as the function counts them equal.
  The spatial index holds no empty geometries, so these rows were missing (#1712).
