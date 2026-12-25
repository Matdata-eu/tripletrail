- `pgr_dijkstraNear` and `pgr_dijkstraNearCost` take `pgr:global false`, as in pgRouting: the
  `cap` nearest ends of each start, such as the nearest depot of each order (#1719). The search
  from each start now stops at its nearest ends.
