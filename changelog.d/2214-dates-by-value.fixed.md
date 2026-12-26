- Search and Records filter and sort dates and times by when they are, whatever UTC offset each is
  written with; one without an offset follows `--time-offset`. They compared the text, so times
  with different offsets were found, left out or ordered wrongly (#2214).
- The date boxes of a Search filter read *from* and *until*, and take in both days: the same day in
  both finds that day, where it found nothing. For a property with times, each has a box for a
  time of day (#2215).
- Durations and times of day (`xsd:duration` and its kinds, `xsd:time`) sort by value in Search and
  Records, and Search filters them from and to, also with `lt`, `le`, `gt`, `ge` and `between` in
  the API (#2266).
