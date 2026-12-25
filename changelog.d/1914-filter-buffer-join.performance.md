- A spatial filter on a geometry computed in the filter itself, such as
  `FILTER(geof:sfWithin(?point, geof:buffer(?river, 500, uom:metre)))`, computes each buffer once
  and searches the spatial index with it (#1914).
