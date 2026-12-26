- RDF/XML writes every blank node label as a valid XML name (`rdf:nodeID="x03c2"` for a label
  that starts with a digit), a different one for each label, so other tools read the file (#2086).
