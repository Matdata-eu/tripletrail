- A write that changes some edges of a cached routing network no longer builds the whole network
  again: the next query evaluates the edge sub-select for those edges only. On a grid of 79,600
  roads, the first route after a changed speed takes 9 ms instead of 0.5 s. See
  [what a write costs](docs/routing.md#what-a-write-costs) (#1732).
