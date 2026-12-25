- The REST API, GraphQL and the OGC API read and give decimals and whole numbers with all their digits.
  A small number such as `1e-7`, as JavaScript and Python write it, was refused for an `xsd:decimal`,
  a long one lost digits without a word, and a whole number beyond 64 bits could not be written (#2006).
