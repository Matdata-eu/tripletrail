- The Records grid and record drawer show values as text people read: a record without a label
  by its IRI's local name, links to other records as chips with their names, booleans as Yes
  or No, and numbers with the unit the shapes give (`rd:unit`, or `qudt:hasUnit` as a symbol
  such as km/h). `/{ds}/search/classes` gives each property's `unit`, the OGC API queryables
  give it as `x-ogc-unit`, and the describe view falls back to `qudt:hasUnit` (#1262).
