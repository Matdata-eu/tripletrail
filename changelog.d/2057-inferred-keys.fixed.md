- With `--rdfs` or `--owl-rl`, the properties of the data keep the keys and the titles they have without
  entailment. An inferred super-property with the same local name, such as `dct:creator` beside
  `ex:creator`, could take `creator` and leave `creator_2` to the property it follows from. No two
  properties of a class have the same title any more: the inferred one is `creator (dct, derived)`
  (#2057).
