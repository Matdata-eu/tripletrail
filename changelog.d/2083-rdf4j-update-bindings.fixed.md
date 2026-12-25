- The RDF4J API binds the values a prepared update gives its variables (`$name=`), alone and in a
  transaction. They were ignored, so a `DELETE` with a bound subject ran for every subject.
