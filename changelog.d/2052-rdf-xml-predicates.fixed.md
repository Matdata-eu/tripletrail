- Data that RDF/XML can't write, such as a predicate that does not end in an XML name, is an
  error that names the predicate instead of a file no parser reads: the server answers 406, and
  `convert`, `query`, `update` and `dump` exit with status 1 and leave no output file (#2052).
