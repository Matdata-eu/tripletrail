- `xsd:float(…)` of a number, and arithmetic and comparisons on the floats it gives, now run on
  the id executor instead of sending the whole query to the evaluator (#1326). BSBM BI Q3,
  which orders products by `xsd:float(?monthCount) / ?monthBeforeCount`, answers about 2.4x
  faster warm (270 → 110 ms on 1.5 million reviews).
