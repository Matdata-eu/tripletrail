- A routing network that is built while data is written stays cached when the writes do not touch
  what its edge query reads, such as vehicle positions. It was thrown away, so that under
  constant writes every route built the network again (#2060).
