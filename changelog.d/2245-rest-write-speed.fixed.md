- A REST write no longer reads the whole dataset again to describe its classes when it only
  changes values: a `PATCH` takes a few milliseconds, whatever else the dataset holds (#2245).
