- A spatial filter on a geometry that a `BIND` computes, such as
  `BIND(geof:buffer(?river, 500, uom:metre) AS ?area) FILTER(geof:sfWithin(?point, ?area))`, computes
  each buffer once and searches the spatial index with it, instead of testing every pair (#1796).
