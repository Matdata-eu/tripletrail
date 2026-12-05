- Belgian Lambert 72 (EPSG:31370) converts through the BD72 → ETRS89 grid by default (#1033):
  PROJ-data's `be_ign_bd72lb72_etrs89lb08.tif` ("(c)2014-2016 Grid created by Nicolas SIMON",
  IGN Belgium, CC BY 4.0, credited in NOTICE and THIRD_PARTY_LICENSES.md) is built in, so
  conversions agree with PROJ and its grid to 0.01 mm instead of the 7-parameter shift's 10 to
  30 cm. `--bd72-grid FILE` / `TRIPLETRAIL_BD72_GRID` still give another copy, and `none` the
  7-parameter shift. See [spatial](docs/spatial.md) and Upgrading.
