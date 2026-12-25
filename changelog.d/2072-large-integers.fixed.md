- An integer beyond 64 bits is a number in expressions, up to 128 bits: `isNumeric`, arithmetic,
  comparison, `SUM` and `ORDER BY` treated it as an error, and so they did a result past 64 bits
  (#2072).
