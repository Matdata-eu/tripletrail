- A literal in SPARQL XML results keeps the whitespace at its ends (#1455): a `SERVICE` answer,
  or an XML results file read by a client, with `<literal> a </literal>` now gives `" a "`
  rather than `"a"`, so joins and `FILTER`s on it see the value the endpoint sent.
