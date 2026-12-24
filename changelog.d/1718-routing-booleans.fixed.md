- `pgr:directed` and the other true-or-false routing parameters answer 400 for any value but `true`,
  `false`, `1` and `0`. Before, `"yes"` or `"True"` meant false, so a route could go against a
  one-way street (#1718).
