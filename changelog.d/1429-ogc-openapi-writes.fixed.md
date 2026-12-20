- The OGC API's OpenAPI definition (`/{ds}/ogc/api`) lists the Part 4 writes to a caller who may
  write (#1429): `POST` on the items, `PUT`, `PATCH` and `DELETE` on a feature, with their bodies,
  `dry`, `timeout`, `If-Match`, `Content-Crs` and answers, as `OPTIONS` allows them. Every read
  lists its `406`, and a write's `404` names the feature by its decoded IRI, as a GET's does.
