- SHACL compares integers and decimals exactly, as SPARQL does, and no longer as doubles (#2560).
  With `sh:maxInclusive 9007199254740992`, the value 9007199254740993 is now a violation; before,
  the two were taken as equal. A decimal and an `xsd:float` are compared as floats, so
  `"0.1"^^xsd:float` is within `sh:maxInclusive 0.1`. An `xsd:integer` may have any number of
  digits.
