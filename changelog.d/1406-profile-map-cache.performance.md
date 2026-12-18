- The map under a shapes profile (`profile=` on `/{ds}/tiles/…`) is served by the dataset's own
  indexes and kept tiles when the profile's collections read the same as the dataset's (#1406):
  on 250,000 features a z8 tile takes 1.7 ms (was 441 ms) and a layer's facets 4.4 ms (was 51 ms).
