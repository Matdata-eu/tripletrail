- A CSV import's link column can name its records by a key of theirs, such as a station's code or
  label (`{"key": "from", "match": "code"}` in `/{ds}/api/import`, and "matched by the Station's
  code" in Records' Import CSV…). A value no record has, or several have, rejects its row with a
  plain reason; `/{ds}/search/classes` lists each link key's `match` keys (#1495).
