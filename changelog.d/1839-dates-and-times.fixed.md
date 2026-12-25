- A property that holds both dates and dates with a time (`xsd:date` and `xsd:dateTime`) is a date
  in the REST and GraphQL APIs, OpenAPI, Records, CSV import, Search and the Map's range filter.
  Before, it was taken as text, so an edit stored a string, which date filters then left out. The
  generated shape lists both datatypes: `sh:datatype ( xsd:date xsd:dateTime )` (#1839).
