- `REGEX` and `REPLACE` read their patterns as XPath does, as `sh:pattern` does (#2567).
  `REGEX("b", "^[a-z-[b]]$")` is false now, since `-[b]` leaves the b out; `\i` and `\c` are the
  characters of XML names; and `&&` within brackets is two times the character. With the flag `x`,
  `#` is a character and starts no comment, and spaces within brackets count.
- The form that edits a shape takes these patterns too; it refused `\i` and `\c` (#2567).
