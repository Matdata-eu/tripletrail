- A filter written as a chain of equalities on one variable, `?v = 1 || ?v = 2 || …`, runs as
  the `IN` list it is: one hash lookup a row instead of one comparison per branch (about 200
  times faster at 2,000 branches), and long chains no longer risk a stack overflow (#1276).
