- Loading a shapefile whose text can't be decoded is now an error that names the `charset`
  option, which gives the encoding (`charset=ISO-8859-1`). Before, the file loaded with `�` for
  every such character (#1754). See [Shapefiles](docs/facade-x.md#shapefiles).
