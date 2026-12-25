- REST API: clients generated from the OpenAPI definition can write. The bodies of `POST`, `PUT` and
  `PATCH` have schemas of their own, without a required `id` or `type` (#2004), and `bbox` is described as
  one parameter with commas. A list with `bbox` given once per number is read too (#2003).
