- The `rail:` names of TripleTrail's own functions (`http://w3id.org/tripletrail/rail#`) and the
  `pgr:` names of its own options and result columns: write them `tt:`
  (`http://w3id.org/tripletrail/fn#`). So `rail:route` is `tt:route`, `rail:kmAt` is `tt:kmAt`,
  `pgr:function`, `pgr:network`, `pgr:constraint` and `pgr:vehicle` are `tt:function`,
  `tt:network`, `tt:constraint` and `tt:vehicle`, and a stored network's `pgr:edgeQuery` is
  `tt:edgeQuery`. What comes from pgRouting stays `pgr:` (`pgr:pgr_dijkstra`, `pgr:start_vid`,
  `pgr:agg_cost`), now with `pgr:alphaShape` and `pgr:analyzeGraph`. The old names give the same
  answers in every 1.x release, also mixed with the new ones (#1934).
