- The writes of the OGC API refuse a geometry with a longitude past 180 or a latitude past 90 degrees
  (422). A client that sends coordinates in metres names their CRS in the header `Content-Crs`, such as
  `<http://www.opengis.net/def/crs/EPSG/0/3857>` (#2646).
