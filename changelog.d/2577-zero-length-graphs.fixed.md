- A path that can have no steps (`ex:a ex:p* ?x`) in a `GRAPH` that doesn't exist no longer gives a row,
  whatever the path looks like, also with `FROM` and in an update. In `EXISTS`, such a path from a
  variable that the row outside binds matches its value, also when the value is in no triple. Both
  are as in Fuseki ([#2577](https://github.com/Matdata-eu/tripletrail/issues/2577)).
