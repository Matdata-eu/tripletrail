- `pgr:K`, `pgr:cap`, `pgr:max_depth` and the other routing parameters that count something refuse
  a number with decimals, and `pgr:distance` a negative number or NaN, with an error that names
  the parameter. They were cut to a whole number or answered nothing (#2017).
