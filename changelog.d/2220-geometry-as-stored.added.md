- **Records:** a geometry stored in a national grid or another CRS can be read and typed in that
  CRS, and is then stored digit for digit; before, only longitude and latitude were taken. In the
  OGC API, `crs` and `Content-Crs` take the CRS a feature is stored in, which a `GET` of the
  feature names in the header `TripleTrail-Stored-Crs` (#2220).
