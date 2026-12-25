- The OpenAPI definitions of the REST API and of OGC API Features say which operations take a
  token, and list the `401` answer (#1734): a generated client has a place for the token, and
  Swagger UI shows **Authorize**. A server without tokens says nothing. See
  [the REST API](docs/server.md#rest-api-json-ld).
