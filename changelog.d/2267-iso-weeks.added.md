- `tt:formatDate` writes ISO 8601 weeks: `"YYYY-'W'ww"` gives `2026-W53` for 1 January 2027. The
  pattern letters `w`, `Y` (the year of the week), `e` (the day of the week, Monday is 1), `D` (the
  day of the year) and `Q` (the quarter) are new. A letter that `tt:formatDate` or `tt:parseDate`
  does not know still gives no value, and a warning in the answer and the log now names it. The
  function matrix lists the letters (#2267).
