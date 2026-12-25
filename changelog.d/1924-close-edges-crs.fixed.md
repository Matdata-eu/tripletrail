- `pgr_findCloseEdges` refuses a point in another coordinate system than the edges, with an error
  that names both systems and says how to transform the point. It compared their bare numbers,
  so it found nothing, or a wrong edge
  ([#1924](https://github.com/Matdata-eu/tripletrail/issues/1924)).
