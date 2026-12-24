- A spatial join of many pairs no longer writes out the distance of each pair when the query does
  not read it (#1700). A join with 13 million pairs takes 18 s instead of 25 s.
