- The Import page keeps the geometry of GeoJSON files and of CSV files with coordinates (#1761).
  A GeoJSON file is drafted as its features, with their properties and geometry, where it gave
  the shape of the JSON before. The columns of a CSV file that hold coordinates or WKT are found
  by name and by value, and a field takes the coordinate system when they are not in degrees.
