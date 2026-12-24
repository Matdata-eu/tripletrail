- `st:ST_GeomFromText(wkt, srid)` keeps the SRID, as `st:ST_GeometryFromText` does. It was
  ignored: the geometry was read as longitude and latitude, so a distance query copied from PostGIS
  found nothing. It also keeps Z and M now, and an SRID of 0 means none in every `*FromText`
  function (#1744).
