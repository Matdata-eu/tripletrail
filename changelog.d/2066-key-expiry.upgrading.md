- `expires` of a key or user in the access configuration must be a date that exists: `2027-02-30` was read
  as 2 March, and now stops the server from starting, with the entry named. A key with a date alone
  works one day longer than before, through the end of that day in UTC (#2066).
