- OGC API filters on an `xsd:gYear` property compare it with whole numbers (`built > 2000`,
  `BETWEEN 2000 AND 2010`), which found nothing, and with a `DATE` or a `TIMESTAMP` by the first day
  of the year, which was wrong for the year itself. The same goes for the first day of an
  `xsd:gYearMonth`, and the temporal functions read both.
