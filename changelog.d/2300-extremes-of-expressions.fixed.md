- `MAX`, `MIN` and `COUNT` of an expression, such as `MAX(?v - ?v0)`, are as fast as of a variable
  that `BIND` gives: after a join on a computed value they took 150 times longer (#2300).
