- The warning that an `st:` function got two coordinate systems looks only at the geometries the query
  asks for. It also came when a query rightly found nothing in a class of one system, because another
  class of the dataset had a second one (#1928).
