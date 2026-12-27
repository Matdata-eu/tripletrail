- `sh:datatype xsd:double` and `xsd:float` report `"Infinity"`, `"inf"` and `"nan"`, which are not
  valid: XSD writes `INF` and `NaN` (#2562).
- `sh:pattern` takes `\i` and `\c`, the characters of XML names, and `[a-z-[aeiou]]` leaves the
  vowels out; it kept them in (#2562).
