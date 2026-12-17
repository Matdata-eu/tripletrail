- The REST API's OpenAPI definition (`/{ds}/api/openapi.json`) lists all a list or a record
  takes and answers: the `timeout` parameter, the GeoJSON and CSV answers (`f=geojson` only for
  a dataset with a geometry) and the `406` for an unknown format, so generated clients and
  validators match the API (#1305).
