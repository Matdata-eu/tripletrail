- `--stats` gives the time each targeted shape took to validate (#938):
  `ttsh:validationMilliseconds` in the report, `validationMilliseconds` in the server's JSON
  answer, `validation_milliseconds` in Python and `ShapeCount::validation_time` in Rust, with
  the shapes it reaches and without writing its results. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
