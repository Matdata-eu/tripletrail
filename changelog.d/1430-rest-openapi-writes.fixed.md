- The REST API's OpenAPI definition lists what a write of one record takes and answers (#1430):
  `dry` and `timeout` on `POST`, `PUT`, `PATCH` and `DELETE` (and `graph` on `POST`), the dry
  run's 200, and 400 and 403, so a client generated from it can make dry runs.
