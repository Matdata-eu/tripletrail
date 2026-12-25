- Three results are now as Fuseki's: a string with a language tag is true in `FILTER` and `IF` when
  it is not empty, a comparison with `NaN` is false instead of an error, and `SUBSTR` rounds
  numbers that are not whole (#2074).
