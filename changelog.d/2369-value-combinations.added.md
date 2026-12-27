- `combinations=true` on the map tiles gives a feature with several values of a facet all of them
  as one text, where it had `__mixed__`, and on `/{ds}/tiles/facets` it adds `combinations`: how
  many features (and with `measure=length`, how many kilometres) have each set of values. The
  texts are the same, so a map can colour and list the combinations (#2369). See
  [Show the features with several values](docs/guide/10-maps-and-apis.md#show-the-features-with-several-values).
