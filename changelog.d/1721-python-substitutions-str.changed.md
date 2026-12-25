- Python: a plain `str` as a value of `substitutions` is a `TypeError` that names the variable and
  asks for `Literal('…')` or `NamedNode('…')`, as in pyoxigraph, in the engine and the remote
  client. The engine read it as an IRI, so a text with a colon found nothing, without an error
  (#1721).
