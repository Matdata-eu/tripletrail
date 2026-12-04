- A numeric range FILTER whose bound is arithmetic on constants (`?l <= 1234 + 5`, as a client
  builds it from a parameter) is answered from the value-ordered index, as a bound written as one
  number is (#965). It was evaluated row by row over the whole predicate. On 1M assets, about
  1,000 rows by length with their code and name went from 97 ms to 2.4-3.3 ms, as fast as the
  subquery form, also after 5,000 small writes. See [the library](docs/library.md).
