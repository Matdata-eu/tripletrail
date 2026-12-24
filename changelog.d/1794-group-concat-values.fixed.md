- `GROUP_CONCAT` over numbers, dates, booleans, IRIs or a mix of them gives their text joined, as
  Fuseki does (`1 2.5 "abc"` gives `1|2.5|abc`). It gave no value as soon as a group held anything but
  strings. A group with an unbound value still has none, as in Fuseki (#1794).
