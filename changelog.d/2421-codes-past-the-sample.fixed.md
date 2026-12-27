- The generated shape of a class with more than 200 records lists every code of a code list in
  `sh:in`, not only those of the 200 records it samples, so validation no longer reports records
  with a rarer code. `GET /$/datasets/{name}/profile` says with `distinctValuesAll` whether a
  list is that of the whole class (#2421).
