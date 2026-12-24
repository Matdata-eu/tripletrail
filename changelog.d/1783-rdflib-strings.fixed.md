- Python: the rdflib store gives a string back as `Literal("oak")`, as rdflib's own stores do. It
  gave `Literal("oak", datatype=XSD.string)`, which rdflib does not treat as equal, so a
  comparison or a lookup in a set found nothing (#1783).
