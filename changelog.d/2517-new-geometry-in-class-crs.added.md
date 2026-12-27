- **Records:** a new record, and one without a geometry, can be given its geometry in the national
  grid (or other CRS) that all the geometries of its class are stored in, digit for digit. In the
  OGC API, `Content-Crs` takes that CRS on `POST`, `PUT` and `PATCH`; `OPTIONS` on the items and a
  `GET` of a feature without a geometry name it in `TripleTrail-Stored-Crs`. A new record whose
  geometry cannot be stored is no longer made without it (#2517).
