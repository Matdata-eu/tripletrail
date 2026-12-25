- Turtle and N3 answers name their charset (`text/turtle; charset=utf-8`), as Fuseki's do. Clients that take
  `text/*` for Latin-1 without one, such as `.text` of Python's requests, read accented letters
  wrong (#2055).
