- The answer of a query ends at `--timeout`, also when all of its rows were found before and its
  client takes them slowly. Such answers, those of many `CONSTRUCT` queries among them, were sent
  until their end.
