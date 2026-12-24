- A routing parameter that takes one value, such as `pgr:constraint` or `pgr:distance`, answers 400
  when it is given a second, different one. Before, only the last value counted, so of two
  `pgr:constraint` conditions one was ignored without an error. Join them with `&&` (#1717).
