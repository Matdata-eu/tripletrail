- **A literal in a triple term keeps the text it was written with**, as Fuseki has it. After loading
  `:r rdf:reifies <<( :track :length 1.50 )>>`, the pattern
  `?r rdf:reifies <<( :track :length 1.50 )>>` found nothing, and neither did a
  `DELETE WHERE` with it, because the query read `1.50` as `1.5`. Both now find the triple.
  `OBJECT()` gives `1.50`, `=` still compares by value, and a pattern with `1.5` finds only `1.5`
  ([#2576](https://github.com/Matdata-eu/tripletrail/issues/2576)).
