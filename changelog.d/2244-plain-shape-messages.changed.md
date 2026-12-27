- What is wrong with a record is said in plain words when its shape has no `sh:message` (#2244):
  "Kamernummer is missing." and "Oppervlakte must be 0 or more." instead of "number: Fails
  sh:minCount" and "Fails sh:minInclusive". The SHACL term is in the message's tooltip. The REST
  API's `violations` and `errors` have these messages too, and the property's name in `name`.
