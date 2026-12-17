- Casts and comparisons follow XSD as Jena and Oxigraph do (#1272): a cast from a string
  ignores whitespace at its ends (`xsd:integer(" 12 ")` is 12), `false < true` is true,
  `xsd:gMonthDay("--02-29")` is valid, and `(1/0) IN ()` is false. A number outside the range
  of its derived type (`"300"^^xsd:byte`) is ill-typed, so `"300"^^xsd:byte + 0` is an error,
  and `xsd:double("infinity")` is an error: only `INF`, `+INF`, `-INF` and `NaN` spell the
  special doubles. See [the guide](docs/guide/11-fuseki.md#small-differences).
