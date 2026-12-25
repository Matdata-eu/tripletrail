- Search and Records compare years (`xsd:gYear`) as numbers: "greater than" and "between" find
  them, and a year has a range with a bar chart instead of a list of single years. Months
  (`xsd:gYearMonth`) are filtered as dates. In `/{ds}/search/classes` their `kind` is `year` and
  `date`; both were `text`. A comparison with a number on a key that holds text, dates or
  booleans answers a 422 that says what to use; it found nothing without a word (#1777).
