- With the BD72 grid built in (#1033), a store that holds Belgian Lambert 72 (EPSG:31370)
  geometries and was made without `--bd72-grid` derives the lon/lat boxes of its projected
  geometries and its spatial index again, once, at its first open, and saves them at the next
  checkpoint; it says so on standard error, and answers as a fresh load would. Stores with no Lambert 72 geometry keep what they saved: their stamp names no
  grid (`no BD72 geometry` in `tripletrail disk-usage`). To keep the 7-parameter shift, and
  every saved box, start with `--bd72-grid none`. See [spatial](docs/spatial.md).
