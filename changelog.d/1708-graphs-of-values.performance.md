- `GRAPH ?g { … }` in a dataset with more than 256 named graphs is answered from the indexes when
  the query names the graphs, as with `VALUES ?g { … }`: only those graphs are read (#1708).
