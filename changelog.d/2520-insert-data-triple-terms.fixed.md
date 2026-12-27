- `INSERT DATA`, and statements sent to the RDF4J API, give a blank node inside a triple term the
  same new label as in the statements around it. It kept the label that the request wrote, so the
  triple term spoke about another node (#2520).
