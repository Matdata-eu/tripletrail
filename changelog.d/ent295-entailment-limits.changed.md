- A write to a dataset that keeps its RDFS or OWL 2 RL entailment (`--rdfs`, `--owl-rl`) is
  refused when it leads to too many inferred triples: at most 10 million, plus 3 for each quad
  the dataset holds and 10 for each triple the write adds. It gets a `422`. The entailment of a
  write of up to 100,000 triples also keeps to `--timeout`, with a `503`. A refused write leaves
  the dataset as it was (enterprise #295).
- With a kept entailment, a load of up to 100,000 triples is entailed from its own triples where
  it can be, no longer from the whole dataset.
