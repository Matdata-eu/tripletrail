- Python, rdflib store: a triple read from a graph is found and removed again when its literal is not
  in rdflib's own form, such as a dateTime that ends in `Z`. `g.remove(triple)` did nothing, without
  an error. Such literals now come back as they are stored (#2038).
- Python, rdflib store: `initBindings` takes names with a `?`, and leaves out variables that the query
  does not have, as rdflib does (#2045).
