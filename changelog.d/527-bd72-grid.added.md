- `serve --bd72-grid FILE` (`TRIPLETRAIL_BD72_GRID`, read by every command) converts Belgian
  Lambert 72 (EPSG:31370) through the BD72 → ETRS89 grid (EPSG:8369): about 1 cm instead of the
  7-parameter datum shift's 10 to 30 cm, matching PROJ to 0.01 mm. NTv2 `.gsb` files and PROJ's
  GeoTIFF grids are read in Rust. The grid (CC-BY 4.0) is not bundled; without it a warning says
  the 7-parameter shift is used (#527). See [spatial.md](docs/spatial.md).
