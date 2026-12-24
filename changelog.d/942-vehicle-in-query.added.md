- A routing query can give the vehicle's values itself, as rows of `?v_property` and `?v_value`
  next to `pgr:rules`, so a vehicle no longer has to be stored first (#942). For a vehicle that
  is stored, a value given in the query replaces the stored one; a `?vehicle` column gives
  several at once. The filtered network is now kept by the values the rules compare, not by the
  vehicle's name: the same train asked for twice finds it ready, and a write to one vehicle no
  longer drops the filtered networks of the others.
