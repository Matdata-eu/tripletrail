- Callers under row rules that hide rows or properties read a dataset with a kept entailment
  (`--rdfs`, `--owl-rl`) as its data is written, without the graph of the inferred triples. The
  rules go by both. The start log and the admin API warn when that graph has a name of its own.
  See [row rules and entailment](docs/enterprise.md#row-rules-and-entailment).
