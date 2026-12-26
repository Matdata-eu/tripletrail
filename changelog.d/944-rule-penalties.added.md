- A route can count what breaks a compatibility rule as a penalty instead of leaving it out (#944).
  The `?rule` sub-select takes `?fail` and `?unknown`: numbers that multiply the cost of an edge the
  rule rejects or cannot tell about, so one query gives the least bad route when none passes every
  rule. `tt:penalty` and `tt:result` say per step what was added and what the rules say of the edge,
  and `penalty` can be a criterion of `tt:paretoRoutes`. Several levels of strictness for one vehicle
  check each rule once. See [Routing](docs/routing.md#penalties-instead-of-leaving-edges-out).
