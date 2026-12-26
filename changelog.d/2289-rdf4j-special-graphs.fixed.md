- On the RDF4J API, `FROM onto:explicit` or `onto:implicit` together with other `FROM` graphs reads
  the statements of those graphs only, `FROM sesame:nil` reads the default graph, and GraphDB's
  special graphs that are not supported are refused by name (#2289).
