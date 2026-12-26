- A `lift` step with an RML, R2RML or YARRRML mapping ends at the step's timeout, and when the
  client leaves, as the other steps do; so do the updates of its `then`, and a mapping's SQL. It
  also ends once it gives more triples than the dataset may hold, or when what it holds takes more
  than the memory a query may use.
