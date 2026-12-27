- `measure=sum:{key}` on `/{ds}/tiles/facets` adds up the numbers of a range facet, such as a
  declared length, per value, per combination of values, for the features without a value and in
  all, and says how many features have no number or 0; with `measure=length` also how long these are
  as drawn (#2163). See
  [Add up a number of the features](docs/guide/10-maps-and-apis.md#add-up-a-number-of-the-features).
