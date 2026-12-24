- Shapefiles keep their accents, heights and whole numbers:
  - Text is decoded with the encoding that the `.cpg` file or the `.dbf` names, or the new
    `charset` option. Before, it was always read as UTF-8, and other text came out with `�`.
    Text that can't be decoded is now an error (#1754).
  - Geometries with heights are written with them, as `POINT Z(…)`; they were dropped (#1752).
  - Numeric fields without decimals give `xsd:integer`, with all their digits, instead of
    `xsd:double` (#1756). A query that matches the double literal itself needs a change.
