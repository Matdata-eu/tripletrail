- **Python:** with the rdflib store, a `Dataset(default_union=True)` or `ConjunctiveGraph` gives a
  triple that is in several graphs once, as rdflib's own store does, so sums over `objects()` are
  right (#2427).
