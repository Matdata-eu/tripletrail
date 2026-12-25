- A property with years, months and full dates (`xsd:gYear`, `xsd:gYearMonth`, `xsd:date`) holds dates of
  several precisions, not text. An edit in Records or through the REST API stores the kind that its text
  is: `1250` a year, `1250-03` a month. It stored a plain string before. Any other text is refused with a 422 that names the
  forms. Search finds such dates with **before**, **after** and **on** (#2056).
