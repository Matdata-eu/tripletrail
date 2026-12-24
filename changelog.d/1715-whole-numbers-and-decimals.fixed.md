- A property that holds both whole numbers and decimals (`12` and `3.5`) is a number in the REST and
  GraphQL APIs, OpenAPI, Records, Search and the Map. Before, it was taken as text, so an edit
  stored `"18"` as a string, which number filters and routing then left out or refused. The
  generated shape lists both datatypes: `sh:datatype ( xsd:integer xsd:decimal )` (#1715).
