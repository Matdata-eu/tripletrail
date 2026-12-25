- An XML literal read from RDF/XML (`rdf:parseType="Literal"`) declares only the namespaces it
  uses, as in exclusive canonical XML, and not every prefix of the document: `<b>x</b>`
  is read as `<b>x</b>` (#2081).
