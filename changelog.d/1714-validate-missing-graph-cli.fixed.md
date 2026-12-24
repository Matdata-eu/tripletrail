- `tripletrail validate` and `tripletrail infer` stop with an error that names the graph when the
  graph given with `--shapes-graph`, `--data-graph` or `--lookup-graph` does not exist (#1714).
  They said that the data conforms, so a misspelt name passed in a script. The `validate` step of a
  pipeline gives a warning in its report. See
  [validation](docs/validation-and-reasoning.md).
