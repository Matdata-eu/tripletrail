- Shapes in the data keep the prefixes that their SPARQL constraints take from an ontology
  (`sh:prefixes`, `sh:declare`). Without them the shapes could not be used, and REST writes and
  the Records page checked nothing without saying so. When shapes can't be used for another
  reason, a write's `violations` now hold one `notChecked` item with the reason, never an empty
  list, and the Records page shows it (#1723).
