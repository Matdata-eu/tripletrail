- An update request of many small operations, such as a `DELETE … INSERT … WHERE` for each of
  20,000 records, is carried out: the limit of 10,000 patterns and expressions now holds for each
  operation instead of all together. The message of a refusal says what to do instead. The
  operations also no longer slow down as their number grows: 4,000 take 0.2 s instead of 20 s
  (#2441).
