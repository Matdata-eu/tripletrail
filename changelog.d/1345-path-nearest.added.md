- The path search takes `path:nearest k` (#1345). It finds the `k` nearest ends of each source
  that meet a condition, given as the target's sub-select (a class, a predicate the end has or
  any pattern; a full-text match in a sub-select before the `SERVICE`), and stops the search
  once it has them.
