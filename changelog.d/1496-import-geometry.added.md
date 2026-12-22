- The CSV import makes the records' geometry from a latitude and a longitude, from X and Y in a
  coordinate system given by its EPSG code (such as Belgian Lambert 72), or from WKT: `geometry`
  in `POST /{ds}/api/import`, and a Geometry section in the Records import's Columns step, with
  each row's point in the review (#1496).
