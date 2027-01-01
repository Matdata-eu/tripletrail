- A `POST`, `PUT` or `PATCH` of a feature (OGC API) whose coordinates can't be degrees, such as
  metres without `Content-Crs`, is refused with 422 and the value. It was written as it was, and the
  Map page then opened on the whole world (#2646).
