- Geometry functions and their aggregates stop at the query's timeout, and hold no more than the
  query's memory limit (at most 1 GiB per call), also in spatial joins and in the
  map's filters by area. `tt:levenshtein`, `tt:jaroWinkler`, `tt:ngramSimilarity` and joins of
  `apf:strSplit` stop at the timeout too, and splitting a text into many parts is faster
  (enterprise #288, #307).
