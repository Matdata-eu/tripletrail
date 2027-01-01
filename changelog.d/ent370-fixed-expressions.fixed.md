- An expression without variables, such as `REPLACE("a-b", "-", "")` in a `BIND`, keeps to the query's timeout
  and memory limit like any other. Short ones are still computed once, when the query is planned.
