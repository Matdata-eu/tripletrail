- `COUNT(expr)` and `COUNT(DISTINCT expr)` count the rows where `expr` has a value and skip
  those where it is an error, as Jena and Oxigraph do, instead of answering unbound for the
  whole group (#1271).
