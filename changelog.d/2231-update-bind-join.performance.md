- An update (or a query on the evaluator) that joins on a value computed with `BIND`, such as each
  stop of a trip with the next one by sequence number + 1, no longer reads every resource with
  that number for each row. With 3,000 trips of 20 stops the update did not finish in 50 s (#2231).
