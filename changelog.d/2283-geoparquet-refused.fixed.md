- A GeoParquet export leaves a line of one point or a ring of fewer than four empty and warns with
  its row, instead of writing a file that GeoPandas and QGIS cannot open. It also warns when a
  geometry literal that cannot be read makes the column text (#2283).
