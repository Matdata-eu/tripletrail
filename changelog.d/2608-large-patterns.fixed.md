- `REGEX` and `REPLACE` take patterns of up to 10 MB when compiled, such as `^\w{1,20}$`, as
  `sh:pattern` does. A pattern that is too large is an error that names it; before, it gave no
  value, so a filter dropped every row.
